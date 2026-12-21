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
struct Radio {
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
impl Drop for Radio {
    fn drop(&mut self) {
        // Stop joins the worker before Box<Tx> and the dynamic library drop.
        unsafe {
            if self.started {
                (self.stop)(self.dev);
            }
            if !self.dev.is_null() {
                (self.close)(self.dev);
            }
            if let Some(exit) = self.exit {
                exit();
            }
        }
    }
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let name = c.address.as_str();
    let lib = match name {
        "hackrf" => load(&["libhackrf.so.0", "libhackrf.0.dylib", "hackrf.dll"])?,
        "airspy" => load(&["libairspy.so.0", "libairspy.0.dylib", "airspy.dll"])?,
        _ => load(&[
            "libairspyhf.so.1",
            "libairspyhf.so.0",
            "libairspyhf.0.dylib",
            "airspyhf.dll",
        ])?,
    };
    let (tx, rx) = sync_channel(8);
    let hf = name == "airspyhf";
    let hackrf = name == "hackrf";
    // SAFETY: signatures from hackrf.h, airspy.h and airspyhf.h.
    unsafe {
        let open = api!(lib,format!("{name}_open"),(*mut Handle)->i32);
        let close = api!(lib,format!("{name}_close"),(Handle)->i32);
        let stop = api!(lib,format!("{name}_stop{}",if hf{""}else{"_rx"}),(Handle)->i32);
        let freq = if hackrf {
            Freq::Large(api!(lib,"hackrf_set_freq",(Handle,u64)->i32))
        } else {
            Freq::Small(api!(lib,format!("{name}_set_freq"),(Handle,u32)->i32))
        };
        let exit = if hf {
            None
        } else {
            let exit = api!(lib,format!("{name}_exit"),()->i32);
            status(api!(lib,format!("{name}_init"),()->i32)(), "Driver init")?;
            Some(exit)
        };
        let mut r = Radio {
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
        };
        let mut dev = null_mut();
        status(open(&mut dev), "Open receiver")?;
        r.dev = dev;
        r.tune(c.center)?;
        let ctx = std::ptr::from_ref(&*r.tx);
        let lib = &r._lib;
        if hackrf {
            status(
                api!(lib,"hackrf_set_sample_rate",(Handle,f64)->i32)(dev, c.rate as f64),
                "Sample rate",
            )?;
            status(
                api!(lib,"hackrf_set_lna_gain",(Handle,u32)->i32)(dev, 16),
                "LNA",
            )?;
            status(
                api!(lib,"hackrf_set_vga_gain",(Handle,u32)->i32)(dev, 20),
                "VGA",
            )?;
            status(
                api!(lib,"hackrf_start_rx",(Handle,unsafe extern "C" fn(*const HackBlock)->i32,*const Tx)->i32)(
                    dev, hack, ctx,
                ),
                "Start HackRF",
            )?;
        } else {
            if !hf {
                status(
                    api!(lib,"airspy_set_sample_type",(Handle,i32)->i32)(dev, 0),
                    "Float IQ",
                )?;
                status(
                    api!(lib,"airspy_set_linearity_gain",(Handle,u8)->i32)(dev, 10),
                    "Gain",
                )?;
            }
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
