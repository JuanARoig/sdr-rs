//! Blocking RX APIs. The drop guard releases resources in reverse acquisition
//! order, including after partially successful opens.
use super::*;
type Cleanup = Box<dyn FnOnce()>;
struct Device {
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
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let lib = match c.address.as_str() {
        "bladerf" => load(&["libbladeRF.2.dylib", "libbladeRF.so.2", "bladeRF.dll"])?,
        "limesdr" => load(&[
            "libLimeSuite.dylib",
            "libLimeSuite.23.11-1.dylib",
            "libLimeSuite.so",
            "LimeSuite.dll",
        ])?,
        "plutosdr" => load(&["libiio.so.0", "libiio.0.dylib", "iio", "libiio.dll"])?,
        _ => load(&["libuhd.so", "libuhd.dylib", "uhd.dll"])?,
    };
    let mut d = Device {
        lib,
        dev: null_mut(),
        rate: c.rate,
        cleanup: vec![],
        rx: Rx::Starting,
    };
    match c.address.as_str() {
        "bladerf" => d.blade(c.center, c.hardware.clock_source)?,
        "limesdr" => d.lime(c.center)?,
        "plutosdr" => d.pluto(c.center)?,
        _ => d.usrp(c.center, &c.hardware.rx_antenna)?,
    }
    crate::source::validate_rate(d.rate)?;
    if c.address != "plutosdr" {
        d.configure_hardware(c)?;
    }
    Ok(Box::new(d))
}
impl Device {
    fn blade(&mut self, hz: u64, clock: Option<crate::source::ClockSource>) -> Result<()> {
        // SAFETY: libbladeRF 2.x, RX X1, SC16_Q11. RX channel 0.
        unsafe {
            let lib = &self.lib;
            let close = api!(lib,"bladerf_close",(Handle)->());
            status(
                api!(lib,"bladerf_open",(*mut Handle,Str)->i32)(&mut self.dev, std::ptr::null()),
                "bladeRF open",
            )?;
            let dev = self.dev;
            self.cleanup.push(Box::new(move || close(dev)));
            if let Some(clock) = clock {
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
            status(
                api!(lib,"bladerf_set_sample_rate",(Handle,i32,u32,*mut u32)->i32)(
                    dev,
                    0,
                    self.rate,
                    &mut self.rate,
                ),
                "bladeRF rate",
            )?;
            status(
                api!(lib,"bladerf_sync_config",(Handle,i32,i32,u32,u32,u32,u32)->i32)(
                    dev, 0, 0, 16, 8192, 8, 1500,
                ),
                "Sync RX",
            )?;
            self.rx = Rx::Blade(vec![]);
            self.tune(hz)?;
            let enable = api!(self.lib,"bladerf_enable_module",(Handle,i32,bool)->i32);
            status(enable(dev, 0, true), "Enable RX")?;
            self.cleanup.push(Box::new(move || {
                enable(dev, 0, false);
            }));
        }
        Ok(())
    }
    fn lime(&mut self, hz: u64) -> Result<()> {
        // SAFETY: LimeSuite legacy C API. Stream stays boxed through destroy.
        unsafe {
            let lib = &self.lib;
            let close = api!(lib,"LMS_Close",(Handle)->i32);
            status(
                api!(lib,"LMS_Open",(*mut Handle,Str,Str)->i32)(
                    &mut self.dev,
                    std::ptr::null(),
                    std::ptr::null(),
                ),
                "Lime open",
            )?;
            let dev = self.dev;
            self.cleanup.push(Box::new(move || {
                close(dev);
            }));
            status(api!(lib,"LMS_Init",(Handle)->i32)(dev), "Lime init")?;
            status(
                api!(lib,"LMS_EnableChannel",(Handle,bool,usize,bool)->i32)(dev, false, 0, true),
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
                    0,
                    &mut actual,
                    null_mut(),
                ),
                "Lime actual rate",
            )?;
            self.rate = actual.round() as u32;
            status(
                api!(lib,"LMS_SetNormalizedGain",(Handle,bool,usize,f64)->i32)(dev, false, 0, 0.5),
                "Lime gain",
            )?;
            self.rx = Rx::Lime(Box::new(LimeStream {
                handle: 0,
                tx: false,
                channel: 0,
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
    fn pluto(&mut self, hz: u64) -> Result<()> {
        // SAFETY: libiio 0.x context owns all device/channel pointers.
        unsafe {
            let lib = &self.lib;
            let destroy = api!(lib,"iio_context_destroy",(Handle)->());
            let ctx = api!(lib,"iio_create_default_context",()->Handle)();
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
                set(adc, c"rf_bandwidth".as_ptr(), self.rate as i64),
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
                buffer,
                channels,
                pending: vec![],
                pos: 0,
            };
        }
        Ok(())
    }
    fn usrp(&mut self, hz: u64, antenna: &str) -> Result<()> {
        // SAFETY: UHD C API, one fc32 host channel over sc16 transport.
        unsafe {
            let lib = &self.lib;
            let free = api!(lib,"uhd_usrp_free",(*mut Handle)->i32);
            status(
                api!(lib,"uhd_usrp_make",(*mut Handle,Str)->i32)(&mut self.dev, c"".as_ptr()),
                "USRP open",
            )?;
            let dev = self.dev;
            self.cleanup.push(Box::new(move || {
                let mut h = dev;
                free(&mut h);
            }));
            if !antenna.is_empty() {
                let name = std::ffi::CString::new(antenna)?;
                status(
                    api!(lib,"uhd_usrp_set_rx_antenna",(Handle,Str,usize)->i32)(
                        dev,
                        name.as_ptr(),
                        0,
                    ),
                    "USRP antenna",
                )?;
            }
            status(
                api!(lib,"uhd_usrp_set_rx_rate",(Handle,f64,usize)->i32)(dev, self.rate as f64, 0),
                "USRP rate",
            )?;
            let mut rate = 0.;
            status(
                api!(lib,"uhd_usrp_get_rx_rate",(Handle,usize,*mut f64)->i32)(dev, 0, &mut rate),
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
            let mut channel = 0;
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
                    Rx::Blade(_) => {
                        api!(lib,"bladerf_set_frequency",(Handle,i32,u64)->i32)(self.dev, 0, hz)
                    }
                    Rx::Lime(_) => api!(lib,"LMS_SetLOFrequency",(Handle,bool,usize,f64)->i32)(
                        self.dev, false, 0, hz as f64,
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
                            0,
                            result.as_mut_ptr(),
                        )
                    }
                },
                "Tuning",
            )
        }
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        let Some(g) = c.gain else { return Ok(()) };
        ensure!(g.is_finite(), "Invalid gain");
        let lib = &self.lib;
        // SAFETY: RX channel zero of the active vendor handle.
        unsafe {
            status(
                match self.rx {
                    Rx::Blade(_) => {
                        api!(lib,"bladerf_set_gain",(Handle,i32,i32)->i32)(self.dev, 0, g as i32)
                    }
                    Rx::Lime(_) => api!(lib,"LMS_SetNormalizedGain",(Handle,bool,usize,f64)->i32)(
                        self.dev,
                        false,
                        0,
                        (g as f64 / 100.).clamp(0., 1.),
                    ),
                    Rx::Usrp { .. } => {
                        api!(lib,"uhd_usrp_set_rx_gain",(Handle,f64,usize,Str)->i32)(
                            self.dev,
                            g as f64,
                            0,
                            c"".as_ptr(),
                        )
                    }
                    _ => bail!("Use Pluto over IP for live gain"),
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
