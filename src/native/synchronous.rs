//! Blocking RX APIs. The drop guard releases resources in reverse acquisition
//! order, including after partially successful opens.
use super::*;
type Cleanup = Box<dyn FnOnce()>;
struct Device {
    applied: crate::source::Hardware,
    bias_guard: bool,
    bias: bool,
    channel: usize,
    cleanup: Vec<Cleanup>,
    dev: Handle,
    rate: u32,
    lib: Library,
    rx: Rx,
}
enum Rx {
    Starting,
    Blade(Vec<i16>),
    Lime(Box<LimeStream>),
    Pluto {
        lo: Handle,
        adc: Handle,
        buffer: Handle,
        channels: [Handle; 2],
        pending: Vec<C>,
        pos: usize,
    },
    Usrp {
        stream: Handle,
        meta: Handle,
    },
}
#[repr(C)]
struct BladeRange {
    min: i64,
    max: i64,
    step: i64,
    scale: f32,
}
#[repr(C)]
#[derive(Default)]
struct LimeRange {
    min: f64,
    max: f64,
    step: f64,
}

// SDR++ lists the minimum, steps from 2 MHz, the maximum, then Auto.
// Auto selects the first bandwidth large enough for the sample rate.
fn preset_bandwidth(index: u16, min: u32, max: u32, lime: bool, rate: u32) -> Result<u32> {
    ensure!(0 < min && min <= max, "Invalid filter range");
    let step = if lime { 1_000_000 } else { 2_000_000 };
    let steps = max.saturating_sub(2_000_000).div_ceil(step);
    let index = u32::from(index);
    let width = if index == 0 {
        min
    } else if index <= steps {
        2_000_000 + (index - 1) * step
    } else if index == steps + 1 {
        max
    } else if rate <= min {
        min
    } else {
        u64::from(rate.max(2_000_000))
            .div_ceil(u64::from(step))
            .saturating_mul(u64::from(step))
            .min(u64::from(max)) as u32
    };
    Ok(width.clamp(min, max))
}

#[repr(C)]
struct LimeStream {
    handle: usize,
    tx: bool,
    channel: u32,
    fifo: u32,
    latency: f32,
    format: i32,
    link: i32,
}
#[repr(C)]
struct Tune {
    freq: f64,
    rf_policy: i32,
    rf: f64,
    dsp_policy: i32,
    dsp: f64,
    args: Str,
}
#[repr(C)]
struct Args {
    cpu: Str,
    wire: Str,
    args: Str,
    channels: *mut usize,
    n: i32,
}
#[repr(C)]
struct Command {
    mode: i32,
    num: usize,
    now: bool,
    secs: i64,
    frac: f64,
}
impl Command {
    fn new(mode: i32) -> Self {
        Self {
            mode,
            num: 0,
            now: true,
            secs: 0,
            frac: 0.,
        }
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        while let Some(f) = self.cleanup.pop() {
            f();
        }
    }
}
pub(super) fn library(name: &str) -> Result<Library> {
    Ok(match name {
        "bladerf" => load(&["libbladeRF.2.dylib", "libbladeRF.so.2", "bladeRF.dll"])?,
        "limesdr" => load(&[
            "libLimeSuite.dylib",
            "libLimeSuite.23.11-1.dylib",
            "libLimeSuite.so",
            "LimeSuite.dll",
        ])?,
        "plutosdr" => load(&["libiio.so.0", "libiio.0.dylib", "iio", "libiio.dll"])?,
        _ => load(&["libuhd.so", "libuhd.dylib", "uhd.dll"])?,
    })
}
pub(crate) fn blade_menu(c: &SourceConfig) -> Result<crate::remote::DeviceMenu> {
    let lib = library("bladerf")?;
    let h = &c.hardware;
    let id = std::ffi::CString::new(format!("*:serial={}", h.serial))?;
    // SAFETY: query libbladeRF 2.x while the device owns the returned range.
    unsafe {
        let close = api!(lib,"bladerf_close",(Handle)->());
        let mut dev = null_mut();
        status(
            api!(lib,"bladerf_open",(*mut Handle,Str)->i32)(
                &mut dev,
                if h.serial.is_empty() {
                    std::ptr::null()
                } else {
                    id.as_ptr()
                },
            ),
            "bladeRF open",
        )?;
        let out = (|| -> Result<crate::remote::DeviceMenu> {
            let mut m = crate::remote::DeviceMenu::default();
            let board = api!(lib,"bladerf_get_board_name",(Handle)->Str)(dev);
            ensure!(!board.is_null(), "Missing bladeRF board name");
            let name = std::ffi::CStr::from_ptr(board).to_bytes();
            ensure!(
                name == b"bladerf1" || name == b"bladerf2",
                "Unknown bladeRF reference clock"
            );
            let ch = i32::from(h.channel) * 2;
            for rate in [true, false] {
                let mut ptr = std::ptr::null();
                let rc = if rate {
                    api!(lib,"bladerf_get_sample_rate_range",(Handle,i32,*mut *const BladeRange)->i32)(
                        dev, ch, &mut ptr,
                    )
                } else {
                    api!(lib,"bladerf_get_bandwidth_range",(Handle,i32,*mut *const BladeRange)->i32)(
                        dev, ch, &mut ptr,
                    )
                };
                status(rc, "bladeRF RX channel range")?;
                let r = ptr.as_ref().context("Missing bladeRF range")?;
                crate::remote::DeviceMenu::values(
                    if rate { &mut m.rates } else { &mut m.widths },
                    r.min as f64,
                    r.max as f64,
                    r.step as f64,
                    if rate {
                        c.rate
                    } else {
                        h.rf_filter.unwrap_or(c.rate)
                    },
                );
            }
            m.rates
                .retain(|hz| crate::source::validate_rate(*hz).is_ok());
            Ok(m)
        })();
        close(dev);
        out
    }
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let lib = library(&c.address)?;
    let mut d = Device {
        bias_guard: false,
        bias: false,
        channel: usize::from(c.hardware.channel),
        lib,
        dev: null_mut(),
        rate: c.rate,
        cleanup: vec![],
        applied: c.hardware.clone(),
        rx: Rx::Starting,
    };
    ensure!(
        c.hardware.rf_filter != Some(0),
        "Invalid hardware bandwidth"
    );
    ensure!(
        d.channel
            <= match c.address.as_str() {
                "usrp" => 31,
                "plutosdr" => 0,
                _ => 1,
            },
        "Unsupported RX channel"
    );
    match c.address.as_str() {
        "bladerf" => d.blade(c.center, &c.hardware)?,
        "limesdr" => d.lime(c.center, &c.hardware)?,
        "plutosdr" => d.pluto(c.center, &c.hardware)?,
        _ => d.usrp(c.center, &c.hardware)?,
    }
    crate::source::validate_rate(d.rate)?;
    if c.bias_tee || c.gain.is_some() || c.hardware.gain_mode.is_some() {
        d.configure_hardware(c)?;
    }
    Ok(Box::new(d))
}
impl Device {
    fn blade(&mut self, hz: u64, h: &crate::source::Hardware) -> Result<()> {
        // SAFETY: libbladeRF 2.x, RX X1, SC16_Q11. RX channel addresses are twice the channel index.
        unsafe {
            let lib = &self.lib;
            let id = std::ffi::CString::new(format!("*:serial={}", h.serial))?;
            let close = api!(lib,"bladerf_close",(Handle)->());
            status(
                api!(lib,"bladerf_open",(*mut Handle,Str)->i32)(
                    &mut self.dev,
                    if h.serial.is_empty() {
                        std::ptr::null()
                    } else {
                        id.as_ptr()
                    },
                ),
                "bladeRF open",
            )?;
            let dev = self.dev;
            self.cleanup.push(Box::new(move || close(dev)));
            if let Some(clock) = h.clock_source {
                let name = api!(lib,"bladerf_get_board_name",(Handle)->Str)(dev);
                ensure!(!name.is_null(), "Missing bladeRF board name");
                let external = i32::from(clock == crate::source::ClockSource::External);
                let code = match std::ffi::CStr::from_ptr(name).to_bytes() {
                    b"bladerf1" => {
                        api!(lib,"bladerf_set_smb_mode",(Handle,i32)->i32)(dev, external * 2)
                    }
                    b"bladerf2" => {
                        api!(lib,"bladerf_set_clock_select",(Handle,i32)->i32)(dev, external)
                    }
                    _ => anyhow::bail!("Unknown bladeRF clock hardware"),
                };
                status(code, "bladeRF clock")?;
            }
            let channel = self.channel as i32 * 2;
            if channel != 0 {
                let count = api!(lib,"bladerf_get_channel_count",(Handle,i32)->usize)(dev, 0);
                ensure!(self.channel < count, "bladeRF RX channel unavailable");
            }
            status(
                api!(lib,"bladerf_set_sample_rate",(Handle,i32,u32,*mut u32)->i32)(
                    dev,
                    channel,
                    self.rate,
                    &mut self.rate,
                ),
                "bladeRF rate",
            )?;
            let mut width = h.rf_filter;
            if let (None, Some(index)) = (width, h.filter_preset) {
                let mut range = std::ptr::null();
                status(
                    api!(lib,"bladerf_get_bandwidth_range",(Handle,i32,*mut *const BladeRange)->i32)(
                        dev, channel, &mut range,
                    ),
                    "bladeRF filter range",
                )?;
                let r = range.as_ref().context("Missing bladeRF filter range")?;
                width = Some(preset_bandwidth(
                    index,
                    r.min.try_into()?,
                    r.max.try_into()?,
                    false,
                    self.rate,
                )?);
            }
            if let Some(bw) = width {
                status(
                    api!(lib,"bladerf_set_bandwidth",(Handle,i32,u32,*mut u32)->i32)(
                        dev,
                        channel,
                        bw,
                        null_mut(),
                    ),
                    "bladeRF bandwidth",
                )?;
            }
            status(
                api!(lib,"bladerf_sync_config",(Handle,i32,i32,u32,u32,u32,u32)->i32)(
                    dev, 0, 0, 16, 8192, 8, 1500,
                ),
                "Sync RX",
            )?;
            self.rx = Rx::Blade(vec![]);
            self.tune(hz)?;
            let enable = api!(self.lib,"bladerf_enable_module",(Handle,i32,bool)->i32);
            status(enable(dev, channel, true), "Enable RX")?;
            self.cleanup.push(Box::new(move || {
                enable(dev, channel, false);
            }));
        }
        Ok(())
    }
    fn lime(&mut self, hz: u64, h: &crate::source::Hardware) -> Result<()> {
        // SAFETY: LimeSuite legacy C API. Stream stays boxed through destroy.
        unsafe {
            let lib = &self.lib;
            let id = std::ffi::CString::new(h.serial.as_str())?;
            let close = api!(lib,"LMS_Close",(Handle)->i32);
            status(
                api!(lib,"LMS_Open",(*mut Handle,Str,Str)->i32)(
                    &mut self.dev,
                    if h.serial.is_empty() {
                        std::ptr::null()
                    } else {
                        id.as_ptr()
                    },
                    std::ptr::null(),
                ),
                "Lime open",
            )?;
            let dev = self.dev;
            self.cleanup.push(Box::new(move || {
                close(dev);
            }));
            status(api!(lib,"LMS_Init",(Handle)->i32)(dev), "Lime init")?;
            let ch = self.channel;
            if ch != 0 {
                let count = api!(lib,"LMS_GetNumChannels",(Handle,bool)->i32)(dev, false);
                ensure!(count > ch as i32, "Lime RX channel unavailable");
            }
            status(
                api!(lib,"LMS_EnableChannel",(Handle,bool,usize,bool)->i32)(dev, false, ch, true),
                "Enable channel",
            )?;
            status(
                api!(lib,"LMS_SetSampleRate",(Handle,f64,usize)->i32)(dev, self.rate as f64, 0),
                "Lime rate",
            )?;
            let mut actual = 0.;
            status(
                api!(lib,"LMS_GetSampleRate",(Handle,bool,usize,*mut f64,*mut f64)->i32)(
                    dev,
                    false,
                    ch,
                    &mut actual,
                    null_mut(),
                ),
                "Lime actual rate",
            )?;
            self.rate = actual.round() as u32;
            status(
                api!(lib,"LMS_SetNormalizedGain",(Handle,bool,usize,f64)->i32)(dev, false, ch, 0.5),
                "Lime gain",
            )?;
            if let Some(a) = h.antenna {
                status(
                    api!(lib,"LMS_SetAntenna",(Handle,bool,usize,usize)->i32)(
                        dev,
                        false,
                        ch,
                        usize::from(a),
                    ),
                    "Lime antenna",
                )?;
            }
            let mut width = h.rf_filter;
            if let (None, Some(index)) = (width, h.filter_preset) {
                let mut r = LimeRange::default();
                status(
                    api!(lib,"LMS_GetLPFBWRange",(Handle,bool,*mut LimeRange)->i32)(
                        dev, false, &mut r,
                    ),
                    "Lime filter range",
                )?;
                ensure!(r.max <= f64::from(u32::MAX), "Invalid Lime filter range");
                width = Some(preset_bandwidth(
                    index,
                    r.min as u32,
                    r.max as u32,
                    true,
                    self.rate,
                )?);
            }
            if let Some(bw) = width {
                status(
                    api!(lib,"LMS_SetLPFBW",(Handle,bool,usize,f64)->i32)(
                        dev,
                        false,
                        ch,
                        f64::from(bw),
                    ),
                    "Lime bandwidth",
                )?;
            }
            self.rx = Rx::Lime(Box::new(LimeStream {
                handle: 0,
                tx: false,
                channel: ch as u32,
                fifo: 262144,
                latency: 0.5,
                format: 0,
                link: 0,
            }));
            self.tune(hz)?;
            let Rx::Lime(st) = &mut self.rx else {
                unreachable!()
            };
            let p = std::ptr::from_mut(&mut **st);
            let destroy = api!(self.lib,"LMS_DestroyStream",(Handle,*mut LimeStream)->i32);
            let stop = api!(self.lib,"LMS_StopStream",(*mut LimeStream)->i32);
            status(
                api!(self.lib,"LMS_SetupStream",(Handle,*mut LimeStream)->i32)(dev, p),
                "Lime setup",
            )?;
            self.cleanup.push(Box::new(move || {
                destroy(dev, p);
            }));
            status(
                api!(self.lib,"LMS_StartStream",(*mut LimeStream)->i32)(p),
                "Lime start",
            )?;
            self.cleanup.push(Box::new(move || {
                stop(p);
            }));
        }
        Ok(())
    }
    fn pluto(&mut self, hz: u64, h: &crate::source::Hardware) -> Result<()> {
        // SAFETY: libiio 0.x context owns all device/channel pointers.
        unsafe {
            let lib = &self.lib;
            let destroy = api!(lib,"iio_context_destroy",(Handle)->());
            let ctx = if h.serial.is_empty() {
                api!(lib,"iio_create_default_context",()->Handle)()
            } else {
                ensure!(h.serial.starts_with("usb:"), "Select a Pluto USB URI");
                let uri = std::ffi::CString::new(h.serial.as_str())?;
                api!(lib,"iio_create_context_from_uri",(Str)->Handle)(uri.as_ptr())
            };
            ensure!(
                !ctx.is_null(),
                "No IIO context. Set IIOD_REMOTE to the Pluto address"
            );
            self.cleanup.push(Box::new(move || destroy(ctx)));
            let find = api!(lib,"iio_context_find_device",(Handle,Str)->Handle);
            let phy = find(ctx, c"ad9361-phy".as_ptr());
            let rx = find(ctx, c"cf-ad9361-lpc".as_ptr());
            ensure!(!phy.is_null() && !rx.is_null(), "Missing Pluto devices");
            let channel = api!(lib,"iio_device_find_channel",(Handle,Str,bool)->Handle);
            let lo = channel(phy, c"altvoltage0".as_ptr(), true);
            let adc = channel(phy, c"voltage0".as_ptr(), false);
            let channels = [
                channel(rx, c"voltage0".as_ptr(), false),
                channel(rx, c"voltage1".as_ptr(), false),
            ];
            ensure!(
                !lo.is_null() && !adc.is_null() && channels.iter().all(|p| !p.is_null()),
                "Missing Pluto channels"
            );
            let set = api!(lib,"iio_channel_attr_write_longlong",(Handle,Str,i64)->i32);
            status(
                set(adc, c"sampling_frequency".as_ptr(), self.rate as i64),
                "Pluto rate",
            )?;
            status(
                set(
                    adc,
                    c"rf_bandwidth".as_ptr(),
                    i64::from(super::pluto::bandwidth(self.rate, h.rf_filter)),
                ),
                "Pluto bandwidth",
            )?;
            status(set(lo, c"frequency".as_ptr(), hz.try_into()?), "Pluto LO")?;
            for ch in channels {
                api!(lib,"iio_channel_enable",(Handle)->())(ch);
            }
            let free = api!(lib,"iio_buffer_destroy",(Handle)->());
            let buffer =
                api!(lib,"iio_device_create_buffer",(Handle,usize,bool)->Handle)(rx, 16384, false);
            ensure!(!buffer.is_null(), "Pluto RX buffer unavailable");
            self.cleanup.push(Box::new(move || free(buffer)));
            self.rx = Rx::Pluto {
                lo,
                adc,
                buffer,
                channels,
                pending: vec![],
                pos: 0,
            };
        }
        Ok(())
    }
    fn usrp(&mut self, hz: u64, h: &crate::source::Hardware) -> Result<()> {
        let antenna = h.rx_antenna.as_str();
        // SAFETY: UHD C API, one fc32 host channel over sc16 transport.
        unsafe {
            let lib = &self.lib;
            let args = std::ffi::CString::new(if h.serial.is_empty() || h.serial.contains('=') {
                h.serial.clone()
            } else {
                format!("serial={}", h.serial)
            })?;
            let free = api!(lib,"uhd_usrp_free",(*mut Handle)->i32);
            status(
                api!(lib,"uhd_usrp_make",(*mut Handle,Str)->i32)(&mut self.dev, args.as_ptr()),
                "USRP open",
            )?;
            let dev = self.dev;
            self.cleanup.push(Box::new(move || {
                let mut h = dev;
                free(&mut h);
            }));
            if !h.uhd_slot.is_empty() {
                let mut spec = null_mut();
                let release = api!(lib,"uhd_subdev_spec_free",(*mut Handle)->i32);
                status(
                    api!(lib,"uhd_subdev_spec_make",(*mut Handle,Str)->i32)(
                        &mut spec,
                        c"".as_ptr(),
                    ),
                    "UHD subdevices",
                )?;
                self.cleanup.push(Box::new(move || {
                    release(&mut spec);
                }));
                status(
                    api!(lib,"uhd_usrp_get_rx_subdev_spec",(Handle,usize,Handle)->i32)(
                        dev, 0, spec,
                    ),
                    "Read UHD slots",
                )?;
                let mut text = [0u8; 4096];
                status(
                    api!(lib,"uhd_subdev_spec_to_string",(Handle,*mut u8,usize)->i32)(
                        spec,
                        text.as_mut_ptr(),
                        text.len(),
                    ),
                    "UHD slot names",
                )?;
                let slots = std::ffi::CStr::from_bytes_until_nul(&text)?.to_str()?;
                self.channel = slots
                    .split_whitespace()
                    .position(|slot| slot.replace(':', ",") == h.uhd_slot)
                    .context(
                        "Saved USRP slot unavailable. Clear the slot to select a channel manually",
                    )?;
            }
            if self.channel != 0 {
                let mut count = 0;
                status(
                    api!(lib,"uhd_usrp_get_rx_num_channels",(Handle,*mut usize)->i32)(
                        dev, &mut count,
                    ),
                    "USRP channels",
                )?;
                ensure!(self.channel < count, "USRP RX channel unavailable");
            }
            if !h.uhd_clock.is_empty() {
                let clock = std::ffi::CString::new(h.uhd_clock.as_str())?;
                status(
                    api!(lib,"uhd_usrp_set_clock_source",(Handle,Str,usize)->i32)(
                        dev,
                        clock.as_ptr(),
                        0,
                    ),
                    "USRP clock",
                )?;
            }
            if !antenna.is_empty() {
                let name = std::ffi::CString::new(antenna)?;
                status(
                    api!(lib,"uhd_usrp_set_rx_antenna",(Handle,Str,usize)->i32)(
                        dev,
                        name.as_ptr(),
                        self.channel,
                    ),
                    "USRP antenna",
                )?;
            }
            status(
                api!(lib,"uhd_usrp_set_rx_rate",(Handle,f64,usize)->i32)(
                    dev,
                    self.rate as f64,
                    self.channel,
                ),
                "USRP rate",
            )?;
            let mut rate = 0.;
            status(
                api!(lib,"uhd_usrp_get_rx_rate",(Handle,usize,*mut f64)->i32)(
                    dev,
                    self.channel,
                    &mut rate,
                ),
                "USRP actual rate",
            )?;
            self.rate = rate.round() as u32;
            let mut make = |name: &str| -> Result<Handle> {
                let free = api!(lib,format!("uhd_{name}_free"),(*mut Handle)->i32);
                let mut h = null_mut();
                status(
                    api!(lib,format!("uhd_{name}_make"),(*mut Handle)->i32)(&mut h),
                    name,
                )?;
                self.cleanup.push(Box::new(move || {
                    free(&mut h);
                }));
                Ok(h)
            };
            let stream = make("rx_streamer")?;
            let meta = make("rx_metadata")?;
            if let Some(bw) = h.rf_filter {
                status(
                    api!(lib,"uhd_usrp_set_rx_bandwidth",(Handle,f64,usize)->i32)(
                        dev,
                        f64::from(bw),
                        self.channel,
                    ),
                    "USRP bandwidth",
                )?;
            }
            let mut channel = self.channel;
            let mut args = Args {
                cpu: c"fc32".as_ptr(),
                wire: c"sc16".as_ptr(),
                args: c"".as_ptr(),
                channels: &mut channel,
                n: 1,
            };
            status(
                api!(lib,"uhd_usrp_get_rx_stream",(Handle,*mut Args,Handle)->i32)(
                    dev, &mut args, stream,
                ),
                "USRP stream",
            )?;
            let command = api!(lib,"uhd_rx_streamer_issue_stream_cmd",(Handle,*const Command)->i32);
            self.rx = Rx::Usrp { stream, meta };
            self.tune(hz)?;
            status(command(stream, &Command::new(97)), "USRP continuous RX")?;
            self.cleanup.push(Box::new(move || {
                command(stream, &Command::new(111));
            }));
        }
        Ok(())
    }
}
impl Source for Device {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        let lib = &self.lib;
        // SAFETY: each arm only accesses its own live driver state.
        unsafe {
            status(
                match &mut self.rx {
                    Rx::Starting => bail!("Device not ready"),
                    Rx::Blade(_) => api!(lib,"bladerf_set_frequency",(Handle,i32,u64)->i32)(
                        self.dev,
                        self.channel as i32 * 2,
                        hz,
                    ),
                    Rx::Lime(_) => api!(lib,"LMS_SetLOFrequency",(Handle,bool,usize,f64)->i32)(
                        self.dev,
                        false,
                        self.channel,
                        hz as f64,
                    ),
                    Rx::Pluto {
                        lo, pending, pos, ..
                    } => {
                        *pos = 0;
                        pending.clear();
                        api!(lib,"iio_channel_attr_write_longlong",(Handle,Str,i64)->i32)(
                            *lo,
                            c"frequency".as_ptr(),
                            hz.try_into()?,
                        )
                    }
                    Rx::Usrp { .. } => {
                        let mut req = Tune {
                            freq: hz as f64,
                            rf_policy: 65,
                            rf: 0.,
                            dsp_policy: 65,
                            dsp: 0.,
                            args: c"".as_ptr(),
                        };
                        let mut result = [0f64; 5];
                        api!(lib,"uhd_usrp_set_rx_freq",(Handle,*mut Tune,usize,*mut f64)->i32)(
                            self.dev,
                            &mut req,
                            self.channel,
                            result.as_mut_ptr(),
                        )
                    }
                },
                "Tuning",
            )
        }
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        use crate::source::GainMode;
        let mode = c.hardware.mode(c.gain);
        let g = c.gain.unwrap_or(20.);
        ensure!(g.is_finite(), "Invalid gain");
        let lib = &self.lib;
        // SAFETY: Only use the active channel selected at open, with the matching vendor API.
        unsafe {
            let h = &c.hardware;
            let old = &self.applied;
            let dev = self.dev;
            let ch = self.channel;
            let filter = h.rf_filter.filter(|_| h.rf_filter != old.rf_filter);
            ensure!(filter != Some(0), "Invalid RF bandwidth");
            // Use the same board and channel as the running stream. Gain-only
            // updates must not change a clock or interrupt phase continuity.
            match self.rx {
                Rx::Blade(_) => {
                    if h.clock_source != old.clock_source
                        && let Some(clock) = h.clock_source
                    {
                        let name = api!(lib,"bladerf_get_board_name",(Handle)->Str)(dev);
                        ensure!(!name.is_null(), "Missing bladeRF board name");
                        let external = i32::from(clock == crate::source::ClockSource::External);
                        let code = match std::ffi::CStr::from_ptr(name).to_bytes() {
                            b"bladerf1" => api!(lib,"bladerf_set_smb_mode",(Handle,i32)->i32)(
                                dev,
                                external * 2,
                            ),
                            b"bladerf2" => api!(lib,"bladerf_set_clock_select",(Handle,i32)->i32)(
                                dev, external,
                            ),
                            _ => anyhow::bail!("Unknown bladeRF clock hardware"),
                        };
                        status(code, "bladeRF clock")?;
                    }
                    if let Some(bw) = filter {
                        let mut actual = 0;
                        status(
                            api!(lib,"bladerf_set_bandwidth",(Handle,i32,u32,*mut u32)->i32)(
                                dev,
                                (ch * 2) as i32,
                                bw,
                                &mut actual,
                            ),
                            "bladeRF bandwidth",
                        )?;
                        ensure!(actual != 0, "bladeRF returned a zero bandwidth");
                    }
                }
                Rx::Lime(_) => {
                    if h.antenna != old.antenna
                        && let Some(a) = h.antenna
                    {
                        status(
                            api!(lib,"LMS_SetAntenna",(Handle,bool,usize,usize)->i32)(
                                dev,
                                false,
                                ch,
                                usize::from(a),
                            ),
                            "Lime antenna",
                        )?;
                    }
                    if let Some(bw) = filter {
                        status(
                            api!(lib,"LMS_SetLPFBW",(Handle,bool,usize,f64)->i32)(
                                dev,
                                false,
                                ch,
                                bw.into(),
                            ),
                            "Lime LPF",
                        )?;
                    }
                }
                Rx::Usrp { .. } => {
                    let antenna = h.rx_antenna.as_str();
                    if h.uhd_clock != old.uhd_clock && !h.uhd_clock.is_empty() {
                        let clock = std::ffi::CString::new(h.uhd_clock.as_str())?;
                        status(
                            api!(lib,"uhd_usrp_set_clock_source",(Handle,Str,usize)->i32)(
                                dev,
                                clock.as_ptr(),
                                0,
                            ),
                            "USRP clock",
                        )?;
                    }
                    if h.rx_antenna != old.rx_antenna && !antenna.is_empty() {
                        let name = std::ffi::CString::new(antenna)?;
                        status(
                            api!(lib,"uhd_usrp_set_rx_antenna",(Handle,Str,usize)->i32)(
                                dev,
                                name.as_ptr(),
                                self.channel,
                            ),
                            "USRP antenna",
                        )?;
                    }

                    if let Some(bw) = filter {
                        status(
                            api!(lib,"uhd_usrp_set_rx_bandwidth",(Handle,f64,usize)->i32)(
                                dev,
                                bw.into(),
                                ch,
                            ),
                            "USRP bandwidth",
                        )?;
                    }
                }
                Rx::Pluto { adc, .. } => {
                    if let Some(bw) = filter {
                        status(
                            api!(lib,"iio_channel_attr_write_longlong",(Handle,Str,i64)->i32)(
                                adc,
                                c"rf_bandwidth".as_ptr(),
                                bw.into(),
                            ),
                            "Pluto bandwidth",
                        )?;
                    }
                }
                Rx::Starting => bail!("Receiver still starting"),
            }
            self.applied = h.clone();
            status(
                match self.rx {
                    Rx::Blade(_) => {
                        let ch = self.channel as i32 * 2;
                        if c.bias_tee != self.bias {
                            let power = api!(lib,"bladerf_set_bias_tee",(Handle,i32,bool)->i32);
                            let dev = self.dev;
                            status(power(dev, ch, c.bias_tee), "bladeRF bias tee")?;
                            if c.bias_tee && !self.bias && !self.bias_guard {
                                self.cleanup.push(Box::new(move || {
                                    power(dev, ch, false);
                                }));
                                self.bias_guard = true;
                            }
                            self.bias = c.bias_tee;
                            if c.gain.is_none() && c.hardware.gain_mode.is_none() {
                                return Ok(());
                            }
                        }
                        if c.hardware.gain_mode.is_some() {
                            status(
                                api!(lib,"bladerf_set_gain_mode",(Handle,i32,i32)->i32)(
                                    self.dev,
                                    ch,
                                    mode.blade(),
                                ),
                                "bladeRF gain mode",
                            )?;
                            if mode != GainMode::Manual {
                                return Ok(());
                            }
                        }
                        api!(lib,"bladerf_set_gain",(Handle,i32,i32)->i32)(self.dev, ch, g as i32)
                    }
                    Rx::Lime(_) if c.hardware.lime_db => {
                        api!(lib,"LMS_SetGaindB",(Handle,bool,usize,u32)->i32)(
                            self.dev,
                            false,
                            self.channel,
                            g.clamp(0., 73.).round() as u32,
                        )
                    }
                    Rx::Lime(_) => api!(lib,"LMS_SetNormalizedGain",(Handle,bool,usize,f64)->i32)(
                        self.dev,
                        false,
                        self.channel,
                        (g as f64 / 100.).clamp(0., 1.),
                    ),
                    Rx::Usrp { .. } => {
                        api!(lib,"uhd_usrp_set_rx_gain",(Handle,f64,usize,Str)->i32)(
                            self.dev,
                            g as f64,
                            self.channel,
                            c"".as_ptr(),
                        )
                    }
                    Rx::Pluto { adc, .. } => {
                        let name = std::ffi::CString::new(mode.pluto())?;
                        let rc = api!(lib,"iio_channel_attr_write",(Handle,Str,Str)->isize)(
                            adc,
                            c"gain_control_mode".as_ptr(),
                            name.as_ptr(),
                        );
                        ensure!(rc >= 0, "Pluto gain mode rejected ({rc})");
                        if mode != GainMode::Manual {
                            return Ok(());
                        }
                        api!(lib,"iio_channel_attr_write_longlong",(Handle,Str,i64)->i32)(
                            adc,
                            c"hardwaregain".as_ptr(),
                            g.round() as i64,
                        )
                    }
                    _ => bail!("Device not ready"),
                },
                "Set RX gain",
            )
        }
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let lib = &self.lib;
        // SAFETY: the SDK receives a sample count bounded by the slice. IIO
        // uses byte counts, with separate signed channels converted by libiio.
        let n = unsafe {
            match &mut self.rx {
                Rx::Starting => bail!("Device not ready"),
                Rx::Blade(buf) => {
                    buf.resize(2 * dst.len(), 0);
                    status(
                        api!(lib,"bladerf_sync_rx",(Handle,*mut i16,u32,Handle,u32)->i32)(
                            self.dev,
                            buf.as_mut_ptr(),
                            dst.len().try_into()?,
                            null_mut(),
                            1500,
                        ),
                        "bladeRF RX",
                    )?;
                    for (x, p) in dst.iter_mut().zip(buf.as_chunks::<2>().0) {
                        *x = C::new(p[0] as f32, p[1] as f32) / 2048.;
                    }
                    dst.len()
                }
                Rx::Lime(st) => {
                    let n = api!(lib,"LMS_RecvStream",(*mut LimeStream,*mut C,usize,Handle,u32)->i32)(
                        &mut **st,
                        dst.as_mut_ptr(),
                        dst.len(),
                        null_mut(),
                        1500,
                    );
                    ensure!(n >= 0, "Lime RX {n}");
                    n as usize
                }
                Rx::Pluto {
                    channels,
                    buffer,
                    pending,
                    pos,
                    ..
                } => {
                    if *pos == pending.len() {
                        let bytes = api!(lib,"iio_buffer_refill",(Handle)->isize)(*buffer);
                        ensure!(bytes > 0, "Pluto refill {bytes}");
                        let read =
                            api!(lib,"iio_channel_read",(Handle,Handle,*mut i16,usize)->usize);
                        let mut a = vec![0i16; 16384];
                        let mut b = vec![0i16; 16384];
                        let n = read(channels[0], *buffer, a.as_mut_ptr(), 32768).min(read(
                            channels[1],
                            *buffer,
                            b.as_mut_ptr(),
                            32768,
                        )) / 2;
                        pending.clear();
                        *pos = 0;
                        pending.extend(
                            a.into_iter()
                                .zip(b)
                                .take(n)
                                .map(|(i, q)| C::new(i as f32, q as f32) / 2048.),
                        );
                    }
                    let n = dst.len().min(pending.len() - *pos);
                    dst[..n].copy_from_slice(&pending[*pos..*pos + n]);
                    *pos += n;
                    n
                }
                Rx::Usrp { stream, meta } => {
                    let mut n = 0;
                    let mut samples = dst.as_mut_ptr().cast();
                    status(
                        api!(lib,"uhd_rx_streamer_recv",(Handle,*mut Handle,usize,*mut Handle,f64,bool,*mut usize)->i32)(
                            *stream,
                            &mut samples,
                            dst.len(),
                            meta,
                            1.5,
                            false,
                            &mut n,
                        ),
                        "USRP RX",
                    )?;
                    n
                }
            }
        };
        ensure!(
            n != 0 && n <= dst.len(),
            "Native RX timed out or returned an invalid block"
        );
        Ok(n)
    }
}

#[test]
fn sdrpp_bandwidth_indices_follow_each_devices_range() -> Result<()> {
    for (lime, expected) in [
        (false, vec![1, 2, 4, 6, 7, 6]),
        (true, vec![1, 2, 3, 4, 5, 6, 7, 5]),
    ] {
        for (index, mhz) in expected.into_iter().enumerate() {
            assert_eq!(
                preset_bandwidth(index as u16, 1_000_000, 7_000_000, lime, 4_500_000)?,
                mhz * 1_000_000
            );
        }
    }
    assert!(preset_bandwidth(1, 3, 2, true, 2).is_err());
    assert_eq!(
        preset_bandwidth(u16::MAX, 1, 7_000_000, true, u32::MAX)?,
        7_000_000
    );
    Ok(())
}
