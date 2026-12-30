//! The C transport handles mapping lifetime and atomic publication. All I/O
//! happens on the existing engine worker. No shared references into USB memory.
use super::Window;
use crate::source::{Format, Source, SourceConfig};
use anyhow::{Result, bail, ensure};
use rustfft::num_complex::Complex32;
use std::{
    ffi::c_void,
    ptr::NonNull,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn sdr_connect(
        out: *mut *mut c_void,
        rate: u32,
        hz: u32,
        gain: i32,
        ppm: i32,
        direct: u32,
        agc: bool,
    ) -> i32;
    fn sdr_wait(d: *mut c_void, cursor: u64) -> i32;
    fn sdr_restart(d: *mut c_void, rate: u32) -> bool;
    fn sdr_tune(d: *mut c_void, hz: u32) -> bool;
    fn sdr_gain(d: *mut c_void, gain: i32) -> bool;
    fn sdr_written(d: *mut c_void) -> u64;
    fn sdr_consumed(d: *mut c_void, position: u64);
    fn sdr_copy(
        d: *mut c_void,
        dst: *mut u8,
        capacity: usize,
        offset: usize,
        first: usize,
        second: usize,
    ) -> bool;
    fn sdr_disconnect(d: *mut c_void);
}

struct Radio {
    rate: u32,
    driver: NonNull<c_void>,
    cursor: u64,
    first_read: bool,
    lost: u64,
    buffer: Vec<u8>,
    recovery: crate::mobile::Recovery,
}

fn gain(cfg: &SourceConfig) -> Result<i32> {
    ensure!(
        !cfg.bias_tee && super::valid_usb_rate(cfg.rate),
        "Use 1.024, 2, 2.048 or 2.4 MS/s with bias power off"
    );
    match cfg.gain {
        None => Ok(-1),
        Some(db) if (0.0..=49.6).contains(&db) => Ok((db * 10.).round() as i32),
        _ => bail!("Invalid RTL-SDR gain"),
    }
}

pub(crate) fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
    let mut ptr = std::ptr::null_mut();
    let hz = cfg.center.try_into()?;
    let setting = gain(cfg)?;
    // SAFETY: connect either initializes one owned mapping or cleans up on failure.
    let code = unsafe {
        sdr_connect(
            &mut ptr,
            cfg.rate,
            hz,
            setting,
            cfg.ppm,
            cfg.direct as u32,
            cfg.digital_agc,
        )
    };
    let driver = match code {
        0 => NonNull::new(ptr).ok_or_else(|| anyhow::anyhow!("Missing USB handle"))?,
        1 => bail!(
            "Enable the driver in Settings under Apps > sdr-rs > Drivers, then connect the RTL-SDR to USB-C."
        ),
        2 => bail!("Driver access denied. Check the Communicates with Drivers entitlement."),
        3 => bail!("The driver cannot read device information. Reconnect the receiver."),
        4 => bail!(
            "USB is busy. Stop other receivers and the RTLBridge server. If none are running, reconnect the RTL-SDR."
        ),
        5 => bail!("The tuner rejected the USB settings. Check the frequency and gain."),
        6 => bail!("The RTL-SDR rejected the sample rate."),
        7 => bail!("Cannot map the USB I/Q buffer. Check the driver version."),
        8 => bail!("The driver could not start the USB stream."),
        11 => bail!(
            "Frequency calibration requires the sdr-rs USB driver. Set correction to zero or switch drivers."
        ),
        10 => bail!("USB requires a physical M-series iPad. Choose Demo in Simulator."),
        _ => bail!("Cannot open the RTL-SDR ({code})"),
    };
    let mut radio = Radio {
        rate: cfg.rate,
        driver,
        cursor: 0,
        first_read: true,
        lost: 0,
        buffer: vec![],
        recovery: Default::default(),
    };
    radio.skip_backlog();
    Ok(Box::new(radio))
}

impl Drop for Radio {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner and the engine has finished reading.
        unsafe { sdr_disconnect(self.driver.as_ptr()) };
    }
}

impl Radio {
    fn written(&self) -> u64 {
        // SAFETY: the connection retains the mapped ring until Drop.
        unsafe { sdr_written(self.driver.as_ptr()) }
    }
    fn publish(&mut self, cursor: u64) {
        self.cursor = cursor;
        // SAFETY: the cursor is a byte counter in the live mapping.
        unsafe { sdr_consumed(self.driver.as_ptr(), cursor) }
    }
    fn skip_backlog(&mut self) {
        self.publish(Window::live_edge(self.written()));
    }

    fn recover(&mut self) -> Result<()> {
        // SAFETY: only the worker can restart its own connection.
        ensure!(
            self.recovery.request(self.rate)
                && unsafe { sdr_restart(self.driver.as_ptr(), self.rate) },
            "USB stalled or repeated samples. Reconnect the RTL-SDR."
        );
        self.skip_backlog();
        Ok(())
    }

    fn copy_pairs(&mut self, plan: &Window) -> Result<()> {
        let (off, a, b) = plan.spans();
        self.buffer.resize(a + b, 0);
        // SAFETY: the destination has room for both spans. C rechecks each range.
        let copied = unsafe {
            sdr_copy(
                self.driver.as_ptr(),
                self.buffer.as_mut_ptr(),
                self.buffer.len(),
                off,
                a,
                b,
            )
        };
        ensure!(copied, "Invalid USB I/Q range");
        Ok(())
    }
}

impl Source for Radio {
    fn lost_samples(&self) -> u64 {
        self.lost
    }
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [Complex32]) -> Result<usize> {
        ensure!(!dst.is_empty(), "Empty I/Q destination");
        // Audio device setup can take longer than the playback queue. Start
        // at the live edge once, before accepting the first sample.
        if std::mem::take(&mut self.first_read) {
            self.skip_backlog();
        }
        let mut started = Instant::now();
        loop {
            if started.elapsed() >= Duration::from_secs(2) {
                self.recover()?;
                started = Instant::now();
            }
            let plan = Window::plan(self.cursor, self.written(), dst.len())?;
            if plan.start == plan.end {
                // SAFETY: the connection and private receive port belong to this worker.
                match unsafe { sdr_wait(self.driver.as_ptr(), self.cursor) } {
                    1 => (),
                    0 => std::thread::sleep(Duration::from_millis(2)), // RTLBridge
                    _ => {
                        self.recover()?;
                        started = Instant::now();
                    }
                }
                continue;
            }
            self.copy_pairs(&plan)?;
            // Producer lapped us during the copy. Discard it without publishing.
            if !plan.intact(self.written()) {
                continue;
            }
            if super::stuck(&self.buffer) {
                self.lost = self.lost.saturating_add((self.buffer.len() / 2) as u64);
                self.recover()?;
                started = Instant::now();
                continue;
            }
            self.recovery.received(self.buffer.len() / 2);
            self.lost = self
                .lost
                .saturating_add(plan.start.saturating_sub(self.cursor) / 2);
            self.publish(plan.end);
            for (z, bytes) in dst.iter_mut().zip(self.buffer.as_chunks::<2>().0) {
                *z = Format::Cu8.decode(bytes);
            }
            return Ok(self.buffer.len() / 2);
        }
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        let hz = hz.try_into()?;
        // SAFETY: only the worker holding this handle issues commands.
        ensure!(
            unsafe { sdr_tune(self.driver.as_ptr(), hz) },
            "RTL-SDR tuning failed"
        );
        self.skip_backlog();
        Ok(())
    }
    fn configure_rtl(&mut self, cfg: &SourceConfig) -> Result<()> {
        let setting = gain(cfg)?;
        // SAFETY: only the worker holding this handle issues commands.
        ensure!(
            unsafe { sdr_gain(self.driver.as_ptr(), setting) },
            "RTL-SDR gain failed"
        );
        Ok(())
    }
}
