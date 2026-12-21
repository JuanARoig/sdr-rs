//! Enumeration never tunes a device. Metis is a user-requested LAN broadcast.
use super::*;
fn metis_reply(packet: &[u8]) -> bool {
    packet.len() >= 60 && packet[..2] == [0xef, 0xfe] && matches!(packet[2], 2 | 3)
}
fn metis() -> Result<Vec<String>> {
    use std::{
        net::UdpSocket,
        time::{Duration, Instant},
    };
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut probe = [0; 64];
    probe[..3].copy_from_slice(&[0xef, 0xfe, 2]);
    let now = Instant::now();
    let mut result = std::collections::BTreeSet::new();
    for _ in 0..2 {
        socket.send_to(&probe, "255.255.255.255:1024")?;
    }
    while now.elapsed() < Duration::from_millis(600) && result.len() < 128 {
        let mut buf = [0; 1024];
        match socket.recv_from(&mut buf) {
            Ok((n, addr)) if metis_reply(&buf[..n]) => {
                result.insert(addr.to_string());
            }
            Err(e)
                if !matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(e.into());
            }
            _ => {}
        }
    }
    Ok(result.into_iter().collect())
}
pub fn enumerate(driver: &str) -> Result<Vec<String>> {
    if driver == "hermes" {
        return metis();
    }
    #[cfg(target_os = "android")]
    bail!("Use the Android USB chooser");
    #[cfg(not(target_os = "android"))]
    desktop(driver)
}

#[cfg(not(target_os = "android"))]
fn desktop(name: &str) -> Result<Vec<String>> {
    if name == "kcsdr" {
        return super::additional::serials();
    }
    #[repr(C)]
    struct List {
        serials: *const Str,
        boards: *const i32,
        indices: *const i32,
        count: i32,
    }
    ensure!(
        matches!(
            name,
            "airspy" | "airspyhf" | "hydrasdr" | "hackrf" | "kcsdr"
        ),
        "This source has no serial discovery"
    );
    let lib = super::callback::library(name)?;
    // SAFETY: the SDK fills at most the supplied capacity. HackRF strings
    // are copied before the list is freed, while the library is loaded.
    unsafe {
        if name == "hackrf" {
            let exit = api!(lib,"hackrf_exit",()->i32);
            let list = api!(lib,"hackrf_device_list",()->*mut List);
            let free = api!(lib,"hackrf_device_list_free",(*mut List)->());
            status(api!(lib,"hackrf_init",()->i32)(), "HackRF init")?;
            let l = list();
            let mut found = vec![];
            if !l.is_null() {
                if !(*l).serials.is_null() {
                    for i in 0..(*l).count.clamp(0, 128) as usize {
                        let serial = *(*l).serials.add(i);
                        if !serial.is_null() {
                            found.push(
                                std::ffi::CStr::from_ptr(serial)
                                    .to_string_lossy()
                                    .into_owned(),
                            );
                        }
                    }
                }
                free(l);
            }
            exit();
            return Ok(found);
        }
        let mut ids = [0; 128];
        let query = api!(lib,format!("{name}_list_devices"),(*mut u64,i32)->i32);
        let n = query(ids.as_mut_ptr(), 128);
        ensure!((0..=128).contains(&n), "Enumeration failed ({n})");
        Ok(ids[..n as usize]
            .iter()
            .map(|id| format!("{id:016x}"))
            .collect())
    }
}
#[cfg(feature = "gui")]
#[derive(Default)]
pub(crate) struct Picker {
    driver: String,
    devices: Vec<String>,
    message: String,
    worker: Option<std::thread::JoinHandle<anyhow::Result<Vec<String>>>>,
}
#[cfg(feature = "gui")]
impl Picker {
    pub fn busy(&self, driver: &str) -> bool {
        self.driver == driver
            && driver != "hermes"
            && self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
    pub fn show(&mut self, ui: &mut eframe::egui::Ui, c: &mut SourceConfig) {
        use std::time::Duration;
        let name = c.address.as_str();
        let lan = name == "hermes";
        if !lan
            && (cfg!(target_os = "android")
                || !matches!(
                    name,
                    "airspy" | "airspyhf" | "hydrasdr" | "hackrf" | "kcsdr"
                ))
        {
            return;
        }
        if self.worker.as_ref().is_some_and(|j| j.is_finished()) {
            let result = self
                .worker
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Detection failed")));
            match result {
                Ok(list) => {
                    self.devices = list;
                    self.message = if self.devices.is_empty() {
                        "No devices found".into()
                    } else {
                        String::new()
                    };
                }
                Err(e) => self.message = e.to_string(),
            }
        }
        if self.worker.is_some() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(80));
            return;
        }
        let auto = !lan && self.driver != name && ui.is_enabled();
        if ui
            .button(if lan {
                "Discover Hermes on LAN"
            } else {
                "Refresh receivers"
            })
            .clicked()
            || auto
        {
            self.driver = name.to_string();
            self.message.clear();
            self.devices.clear();
            let key = self.driver.clone();
            self.worker = Some(std::thread::spawn(move || enumerate(&key)));
            ui.ctx().request_repaint();
        }
        if self.driver == name {
            if !self.message.is_empty() {
                ui.small(&self.message);
            }
            let selected = if lan {
                &mut c.hardware.endpoint
            } else {
                &mut c.hardware.serial
            };
            for dev in &self.devices {
                ui.selectable_value(selected, dev.clone(), dev);
            }
        }
    }
}
#[test]
fn discovery_reply_has_device_status() {
    let mut b = [0; 60];
    b[..3].copy_from_slice(&[239, 254, 2]);
    assert!(metis_reply(&b));
    assert!(!metis_reply(&b[..59]));
    b[2] = 1;
    assert!(!metis_reply(&b));
}
