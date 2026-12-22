//! SDRplay Hardware API 3.15, single tuner A or B.
//! ABI reference sections 2.1–2.4 and 2.10 in the vendor specification.
//! Check the runtime version *before* passing any versioned structure.
use super::*;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::Duration,
};

#[repr(C)]
#[derive(Clone, Copy)]
struct Descriptor {
    serial: [u8; 64],
    model: u8,
    tuner: i32,
    duo_mode: i32,
    valid: u8,
    duo_rate: f64,
    dev: Handle,
}
// Only the SDK allocates these parameter blocks. Use their documented prefixes
// by pointer, never copy a prefix over a whole parameter block.
#[repr(C)]
struct DevicePrefix {
    ppm: f64,
    rate: f64,
    _reserved: [u8; 28],
    a_notch: u8,
    a_dab: u8,
    _other: [u8; 7],
    dx_bias: u8,
    _pad: [u8; 2],
    dx_antenna: i32,
    dx_notch: u8,
    dx_dab: u8,
}
#[repr(C)]
struct Gain {
    reduction: i32,
    lna: u8,
    sync: u8,
    minimum: i32,
    values: [f32; 3],
}
#[repr(C)]
struct ChannelPrefix {
    bandwidth: i32,
    if_khz: i32,
    lo_mode: i32,
    gain: Gain,
    frequency: f64,
    _reserved: [u8; 32],
    agc: i32,
    set_point: i32,
    attack: u16,
    decay: u16,
    delay: u16,
    threshold: u16,
    _other: [u8; 8],
    a_bias: u8,
    _pad: [u8; 3],
    two_bias: u8,
    _pad2: [u8; 3],
    two_port: i32,
    two_antenna: i32,
    two_notch: u8,
    _pad3: [u8; 3],
    duo_bias: u8,
    _pad4: [u8; 3],
    duo_port: i32,
    duo_am: u8,
    duo_notch: u8,
    duo_dab: u8,
}
#[repr(C)]
struct Parameters {
    device: *mut DevicePrefix,
    a: *mut ChannelPrefix,
    b: *mut ChannelPrefix,
}
type Update = unsafe extern "C" fn(Handle, i32, u32, u32) -> i32;
type Samples = unsafe extern "C" fn(*const i16, *const i16, Handle, u32, u32, *const ContextData);
#[repr(C)]
struct Callbacks {
    a: Samples,
    b: Option<Samples>,
    event: unsafe extern "C" fn(i32, i32, Handle, *const ContextData),
}
struct ContextData {
    tx: SyncSender<Vec<C>>,
    removed: AtomicBool,
    overload: AtomicBool,
}
unsafe extern "C" fn samples(
    i: *const i16,
    q: *const i16,
    _: Handle,
    n: u32,
    _: u32,
    ctx: *const ContextData,
) {
    if !(1..=4_194_304).contains(&n) || i.is_null() || q.is_null() || ctx.is_null() {
        return;
    }
    // SAFETY: both channel arrays are owned by the API until the callback returns.
    let (i, q, ctx) = unsafe {
        (
            std::slice::from_raw_parts(i, n as usize),
            std::slice::from_raw_parts(q, n as usize),
            &*ctx,
        )
    };
    let data = i
        .iter()
        .zip(q)
        .map(|(&i, &q)| C::new(i as f32, q as f32) / 32768.)
        .collect();
    let _ = ctx.tx.try_send(data);
}
unsafe extern "C" fn event(id: i32, _: i32, _: Handle, ctx: *const ContextData) {
    if ctx.is_null() {
        return;
    }
    // Signal the owning thread instead of calling the API concurrently.
    let ctx = unsafe { &*ctx };
    match id {
        1 => ctx.overload.store(true, Ordering::Release),
        2 | 4 => ctx.removed.store(true, Ordering::Release),
        _ => {}
    }
}
struct Rsp {
    device: Box<Descriptor>,
    channel: *mut ChannelPrefix,
    params: *mut DevicePrefix,
    applied: SourceConfig,
    rate: u32,
    locked: bool,
    selected: bool,
    running: bool,
    ctx: Box<ContextData>,
    callbacks: Box<Callbacks>,
    rx: Receiver<Vec<C>>,
    block: Vec<C>,
    pos: usize,
    update: Update,
    uninit: unsafe extern "C" fn(Handle) -> i32,
    release: unsafe extern "C" fn(*mut Descriptor) -> i32,
    unlock: unsafe extern "C" fn() -> i32,
    close: unsafe extern "C" fn() -> i32,
    _lib: Library,
}
impl Drop for Rsp {
    fn drop(&mut self) {
        // The service must finish all callbacks before we free the context.
        unsafe {
            if self.running {
                if self.applied.bias_tee {
                    let mut off = self.applied.clone();
                    off.bias_tee = false;
                    let _ = self.configure_hardware(&off);
                }
                (self.uninit)(self.device.dev);
            }
            if self.selected {
                (self.release)(&mut *self.device);
            }
            if self.locked {
                (self.unlock)();
            }
            (self.close)();
        }
    }
}
fn compatible(version: f32) -> Result<()> {
    ensure!(
        (version - 3.15).abs() < 0.0001,
        "SDRplay API {version} is unsupported. Install 3.15 or use sdrplay-module"
    );
    Ok(())
}
fn rsp_library() -> Result<Library> {
    let lib = load(&[
        "libsdrplay_api.so.3",
        "libsdrplay_api.so",
        "libsdrplay_api.dylib",
        "sdrplay_api.dll",
    ])?;
    // Fail before opening the service or selecting hardware on a partial install.
    for symbol in [
        "ApiVersion",
        "Open",
        "Close",
        "LockDeviceApi",
        "UnlockDeviceApi",
        "GetDevices",
        "SelectDevice",
        "ReleaseDevice",
        "GetDeviceParams",
        "Init",
        "Uninit",
        "Update",
    ] {
        let name = format!("sdrplay_api_{symbol}");
        // SAFETY: presence check only. Calls use the typed prototypes below.
        unsafe { lib.get::<*const c_void>(name.as_bytes()) }.with_context(|| {
            format!("Missing {name}. Install SDRplay API 3.15 or select sdrplay-module")
        })?;
    }
    Ok(lib)
}
fn serial(d: &Descriptor) -> Option<&str> {
    std::ffi::CStr::from_bytes_until_nul(&d.serial)
        .ok()?
        .to_str()
        .ok()
        .filter(|s| !s.is_empty())
}
#[cfg(not(target_os = "android"))]
pub(super) fn enumerate() -> Result<Vec<String>> {
    let lib = rsp_library()?;
    // SAFETY: check the descriptor ABI before use. The service and its lock
    // are released even when the SDK reports a version or enumeration error.
    unsafe {
        let version = api!(lib,"sdrplay_api_ApiVersion",(*mut f32)->i32);
        let lock = api!(lib,"sdrplay_api_LockDeviceApi",()->i32);
        let unlock = api!(lib,"sdrplay_api_UnlockDeviceApi",()->i32);
        let close = api!(lib,"sdrplay_api_Close",()->i32);
        let get = api!(lib,"sdrplay_api_GetDevices",(*mut Descriptor,*mut u32,u32)->i32);
        status(api!(lib,"sdrplay_api_Open",()->i32)(), "SDRplay service")?;
        let result = (|| -> Result<Vec<String>> {
            let mut ver = 0.;
            status(version(&mut ver), "SDRplay API version")?;
            compatible(ver)?;
            let mut list: [Descriptor; 16] = std::mem::zeroed();
            let mut n = 0;
            status(lock(), "SDRplay device lock")?;
            let rc = get(list.as_mut_ptr(), &mut n, 16);
            let released = unlock();
            status(rc, "SDRplay enumeration")?;
            status(released, "SDRplay unlock")?;
            ensure!(n <= 16, "Invalid SDRplay count");
            Ok(list
                .iter()
                .take(n as usize)
                .filter(|d| d.valid != 0)
                .filter_map(serial)
                .map(str::to_owned)
                .collect())
        })();
        let rc = close();
        let names = result?;
        status(rc, "SDRplay close")?;
        Ok(names)
    }
}
pub(super) fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
    let h = &cfg.hardware;
    ensure!(
        h.if_mode <= 6 && h.agc.valid(),
        "Invalid SDRplay IF or AGC parameters"
    );
    let (if_khz, bw, adc, output) = h.low_if().unwrap_or((0, 0, cfg.rate, cfg.rate));
    ensure!(
        (2000000..=10000000).contains(&adc),
        "SDRplay requires 2–10 MS/s"
    );
    let lib = rsp_library()?;
    let (tx, rx) = sync_channel(16);
    // SAFETY: resolve lifecycle functions before opening the service. Rsp
    // then owns and releases all successfully acquired resources on errors.
    unsafe {
        let version = api!(lib,"sdrplay_api_ApiVersion",(*mut f32)->i32);
        let lock = api!(lib,"sdrplay_api_LockDeviceApi",()->i32);
        let unlock = api!(lib,"sdrplay_api_UnlockDeviceApi",()->i32);
        let close = api!(lib,"sdrplay_api_Close",()->i32);
        let uninit = api!(lib,"sdrplay_api_Uninit",(Handle)->i32);
        let release = api!(lib,"sdrplay_api_ReleaseDevice",(*mut Descriptor)->i32);
        let update = api!(lib,"sdrplay_api_Update",(Handle,i32,u32,u32)->i32);
        status(api!(lib,"sdrplay_api_Open",()->i32)(), "SDRplay service")?;
        let mut rsp = Rsp {
            device: Box::new(std::mem::zeroed()),
            channel: null_mut(),
            params: null_mut(),
            applied: SourceConfig::default(),
            rate: output,
            locked: false,
            selected: false,
            running: false,
            ctx: Box::new(ContextData {
                tx,
                removed: AtomicBool::new(false),
                overload: AtomicBool::new(false),
            }),
            callbacks: Box::new(Callbacks {
                a: samples,
                b: None,
                event,
            }),
            rx,
            block: vec![],
            pos: 0,
            update,
            uninit,
            release,
            unlock,
            close,
            _lib: lib,
        };
        let mut ver = 0.;
        status(version(&mut ver), "SDRplay API version")?;
        compatible(ver)?;
        let lib = &rsp._lib;
        status(lock(), "SDRplay device lock")?;
        rsp.locked = true;
        let mut list: [Descriptor; 16] = std::mem::zeroed();
        let mut n = 0;
        status(
            api!(lib,"sdrplay_api_GetDevices",(*mut Descriptor,*mut u32,u32)->i32)(
                list.as_mut_ptr(),
                &mut n,
                16,
            ),
            "SDRplay enumeration",
        )?;
        *rsp.device = list
            .into_iter()
            .take(n as usize)
            .filter(|d| d.valid != 0)
            .filter(|d| h.serial.is_empty() || serial(d) == Some(h.serial.as_str()))
            .nth(if h.serial.is_empty() { cfg.device } else { 0 })
            .context("SDRplay receiver unavailable")?;
        let ch = cfg.hardware.channel;
        ensure!(
            ch == 0 || (ch == 1 && rsp.device.model == 3 && !cfg.hardware.high_z),
            "Channel 1 requires RSPduo tuner B with high impedance off"
        );
        let tuner = 1 + i32::from(ch);
        if rsp.device.model == 3 {
            ensure!(
                rsp.device.duo_mode & 1 != 0 && rsp.device.tuner & tuner != 0,
                "Selected RSPduo tuner is unavailable"
            );
            rsp.device.duo_mode = 1;
            rsp.device.tuner = tuner;
            if ch == 1 {
                rsp.callbacks.b = Some(samples);
            }
        }
        status(
            api!(lib,"sdrplay_api_SelectDevice",(*mut Descriptor)->i32)(&mut *rsp.device),
            "Select SDRplay",
        )?;
        rsp.selected = true;
        status(unlock(), "SDRplay device unlock")?;
        rsp.locked = false;
        let dev = rsp.device.dev;
        ensure!(!dev.is_null(), "No SDRplay handle");
        let mut params = null_mut();
        status(
            api!(lib,"sdrplay_api_GetDeviceParams",(Handle,*mut *mut Parameters)->i32)(
                dev,
                &mut params,
            ),
            "SDRplay parameters",
        )?;
        ensure!(
            !params.is_null() && !(*params).device.is_null(),
            "Missing SDRplay tuner parameters"
        );
        (*(*params).device).rate = f64::from(adc);
        rsp.channel = if ch == 1 { (*params).b } else { (*params).a };
        ensure!(!rsp.channel.is_null(), "Missing selected tuner parameters");
        rsp.params = (*params).device;
        (*rsp.channel).if_khz = if_khz;
        (*rsp.channel).agc = 0;
        (*rsp.channel).bandwidth = if bw != 0 {
            bw
        } else if let Some(manual) = h.rf_filter {
            ensure!(
                crate::source::RSP_BW.contains(&manual),
                "Unsupported SDRplay bandwidth"
            );
            (manual / 1000) as i32
        } else {
            match cfg.rate {
                8000000.. => 8000,
                7000000.. => 7000,
                6000000.. => 6000,
                5000000.. => 5000,
                _ => 1536,
            }
        };
        (*rsp.channel).frequency = cfg.center as f64;
        status(
            api!(lib,"sdrplay_api_Init",(Handle,*mut Callbacks,*const ContextData)->i32)(
                dev,
                &mut *rsp.callbacks,
                &*rsp.ctx,
            ),
            "Start SDRplay",
        )?;
        rsp.running = true;
        rsp.configure_hardware(cfg)?;
        Ok(Box::new(rsp))
    }
}
impl Source for Rsp {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn rsp_model(&self) -> Option<u8> {
        Some(self.device.model)
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        let h = &c.hardware;
        ensure!(h.agc.valid(), "Invalid SDRplay AGC parameters");
        let old = &self.applied.hardware;
        let model = self.device.model;
        ensure!(
            !c.bias_tee || matches!(model, 2 | 3 | 4 | 6 | 7 | 255),
            "No bias tee on this RSP"
        );
        ensure!(
            !h.high_z || (matches!(model, 2 | 3) && self.device.tuner != 2 && !c.bias_tee),
            "High-Z needs an RSP2 or RSPduo with bias off"
        );
        ensure!(
            h.antenna.is_none_or(|a| match model {
                2 => a < 2,
                4 | 7 => a < 3,
                _ => a == 0,
            }),
            "Antenna unavailable on this SDRplay model"
        );
        ensure!(
            !h.dab_notch || matches!(model, 3 | 4 | 6 | 7 | 255),
            "DAB notch unavailable"
        );
        ensure!(
            !h.notch || matches!(model, 2 | 3 | 4 | 6 | 7 | 255),
            "RF notch unavailable"
        );
        ensure!(
            h.vga.is_none_or(|v| (20..=59).contains(&v)) && h.lna.unwrap_or(0) <= 27,
            "Invalid SDRplay gain"
        );
        let (mut mask, mut ext) = (0u32, 0u32);
        let bias = c.bias_tee != self.applied.bias_tee;
        let antenna = h.antenna != old.antenna;
        let port = h.high_z != old.high_z;
        let rf = h.notch != old.notch;
        let dab = h.dab_notch != old.dab_notch;
        // SAFETY: the checked 3.15 service owns both parameter blocks until
        // release. Only touch the documented fields of the selected model.
        unsafe {
            let d = self.params;
            let t = self.channel;
            if h.lna != old.lna || h.vga != old.vga {
                if let Some(v) = h.vga {
                    (*t).gain.reduction = v.into();
                }
                if let Some(l) = h.lna {
                    (*t).gain.lna = l;
                }
                mask |= 0x8000;
            }
            if h.if_agc != old.if_agc
                || (h.if_agc && h.agc != old.agc)
                || (h.vga != old.vga && !h.if_agc)
            {
                (*t).agc = if h.if_agc { 4 } else { 0 };
                (*t).set_point = h.agc.set_point;
                (*t).attack = h.agc.attack;
                (*t).decay = h.agc.decay;
                (*t).delay = h.agc.delay;
                (*t).threshold = h.agc.threshold;
                mask |= 0x01000000;
            }
            match model {
                6 | 255 => {
                    if bias {
                        (*t).a_bias = c.bias_tee.into();
                        mask |= 0x10;
                    }
                    if rf {
                        (*d).a_notch = h.notch.into();
                        mask |= 0x20;
                    }
                    if dab {
                        (*d).a_dab = h.dab_notch.into();
                        mask |= 0x40;
                    }
                }
                2 => {
                    if bias {
                        (*t).two_bias = c.bias_tee.into();
                        mask |= 0x80;
                    }
                    if port {
                        (*t).two_port = h.high_z.into();
                        mask |= 0x100;
                    }
                    if antenna {
                        (*t).two_antenna = 5 + i32::from(h.antenna.unwrap_or(0));
                        mask |= 0x200;
                    }
                    if rf {
                        (*t).two_notch = h.notch.into();
                        mask |= 0x400;
                    }
                }
                3 => {
                    if bias {
                        (*t).duo_bias = c.bias_tee.into();
                        mask |= 0x08000000;
                    }
                    if port {
                        (*t).duo_port = h.high_z.into();
                        mask |= 0x10000000;
                    }
                    if rf {
                        (*t).duo_notch = h.notch.into();
                        mask |= 0x40000000;
                    }
                    if dab {
                        (*t).duo_dab = h.dab_notch.into();
                        mask |= 0x80000000;
                    }
                }
                4 | 7 => {
                    if bias {
                        (*d).dx_bias = c.bias_tee.into();
                        ext |= 2;
                    }
                    if antenna {
                        (*d).dx_antenna = h.antenna.unwrap_or(0).into();
                        ext |= 4;
                    }
                    if rf {
                        (*d).dx_notch = h.notch.into();
                        ext |= 8;
                    }
                    if dab {
                        (*d).dx_dab = h.dab_notch.into();
                        ext |= 16;
                    }
                }
                _ => {}
            }
            if mask | ext != 0 {
                if c.bias_tee {
                    self.applied.bias_tee = true;
                }
                status(
                    (self.update)(
                        self.device.dev,
                        if self.device.model == 3 {
                            self.device.tuner
                        } else {
                            1
                        },
                        mask,
                        ext,
                    ),
                    "SDRplay controls",
                )?;
            }
        }
        self.applied = c.clone();
        Ok(())
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        ensure!(
            !self.ctx.removed.load(Ordering::Acquire),
            "SDRplay disconnected"
        );
        unsafe {
            (*self.channel).frequency = hz as f64;
            status(
                (self.update)(
                    self.device.dev,
                    if self.device.model == 3 {
                        self.device.tuner
                    } else {
                        1
                    },
                    0x00020000,
                    0,
                ),
                "SDRplay tune",
            )?;
        }
        self.block.clear();
        self.pos = 0;
        while self.rx.try_recv().is_ok() {}
        Ok(())
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        ensure!(
            !self.ctx.removed.load(Ordering::Acquire),
            "SDRplay disconnected"
        );
        if self.ctx.overload.swap(false, Ordering::AcqRel) {
            status(
                unsafe {
                    (self.update)(
                        self.device.dev,
                        if self.device.model == 3 {
                            self.device.tuner
                        } else {
                            1
                        },
                        0x04000000,
                        0,
                    )
                },
                "SDRplay overload acknowledgement",
            )?;
        }
        if self.pos == self.block.len() {
            self.block = self
                .rx
                .recv_timeout(Duration::from_secs(2))
                .context("No SDRplay samples")?;
            self.pos = 0;
        }
        let n = dst.len().min(self.block.len() - self.pos);
        dst[..n].copy_from_slice(&self.block[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[test]
fn api_layout_and_split_iq() {
    assert!(compatible(3.15).is_ok() && compatible(3.13).is_err() && compatible(f32::NAN).is_err());
    assert_eq!(std::mem::offset_of!(Descriptor, tuner), 68);
    assert_eq!(std::mem::offset_of!(Descriptor, dev), 88);
    assert_eq!(std::mem::offset_of!(ChannelPrefix, frequency), 40);
    use std::mem::offset_of;
    assert_eq!(offset_of!(ChannelPrefix, agc), 80);
    assert_eq!(offset_of!(ChannelPrefix, set_point), 84);
    assert_eq!(offset_of!(ChannelPrefix, attack), 88);
    assert_eq!(offset_of!(ChannelPrefix, threshold), 94);
    assert_eq!(offset_of!(ChannelPrefix, a_bias), 104);
    assert_eq!(offset_of!(ChannelPrefix, two_antenna), 116);
    assert_eq!(offset_of!(ChannelPrefix, duo_dab), 134);
    assert_eq!(offset_of!(DevicePrefix, a_notch), 44);
    assert_eq!(offset_of!(DevicePrefix, dx_bias), 53);
    assert_eq!(offset_of!(DevicePrefix, dx_antenna), 56);
    assert_eq!(offset_of!(DevicePrefix, dx_dab), 61);

    let (tx, rx) = sync_channel(1);
    let ctx = ContextData {
        tx,
        overload: AtomicBool::new(false),
        removed: AtomicBool::new(false),
    };
    unsafe {
        samples(
            [-32768, 0].as_ptr(),
            [16384, 0].as_ptr(),
            null_mut(),
            2,
            0,
            &ctx,
        );
        event(1, 1, null_mut(), &ctx);
        event(2, 1, null_mut(), &ctx);
    }
    assert_eq!(rx.recv().unwrap(), [C::new(-1., 0.5), C::ZERO]);
    assert!(ctx.removed.load(Ordering::Acquire) && ctx.overload.load(Ordering::Acquire));
}
