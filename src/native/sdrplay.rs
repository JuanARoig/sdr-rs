//! SDRplay Hardware API 3.15, zero IF, single tuner A.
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
pub(super) fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
    ensure!(
        (2000000..=10000000).contains(&cfg.rate),
        "SDRplay requires 2–10 MS/s"
    );
    let lib = load(&[
        "libsdrplay_api.so.3",
        "libsdrplay_api.so",
        "libsdrplay_api.dylib",
        "sdrplay_api.dll",
    ])?;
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
            rate: cfg.rate,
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
            .nth(cfg.device)
            .context("SDRplay receiver unavailable")?;
        if rsp.device.model == 3 {
            ensure!(
                rsp.device.duo_mode & 1 != 0 && rsp.device.tuner & 1 != 0,
                "RSPduo single tuner A is unavailable"
            );
            rsp.device.duo_mode = 1;
            rsp.device.tuner = 1;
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
            !params.is_null() && !(*params).device.is_null() && !(*params).a.is_null(),
            "Missing SDRplay tuner parameters"
        );
        (*(*params).device).rate = f64::from(cfg.rate);
        rsp.channel = (*params).a;
        (*rsp.channel).if_khz = 0;
        (*rsp.channel).bandwidth = match cfg.rate {
            8000000.. => 8000,
            7000000.. => 7000,
            6000000.. => 6000,
            5000000.. => 5000,
            _ => 1536,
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
        Ok(Box::new(rsp))
    }
}
impl Source for Rsp {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        ensure!(
            !self.ctx.removed.load(Ordering::Acquire),
            "SDRplay disconnected"
        );
        unsafe {
            (*self.channel).frequency = hz as f64;
            status(
                (self.update)(self.device.dev, 1, 0x00020000, 0),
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
                unsafe { (self.update)(self.device.dev, 1, 0x04000000, 0) },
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
