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
fn devices(name: &str) -> Result<Vec<String>> {
    #[repr(C)]
    struct BladeInfo {
        backend: i32,
        serial: [u8; 33],
        bus: u8,
        addr: u8,
        instance: u32,
        manufacturer: [u8; 33],
        product: [u8; 33],
    }
    let lib = super::synchronous::library(name)?;
    let entry = |a: &[u8]| -> Result<String> {
        Ok(std::ffi::CStr::from_bytes_until_nul(a)?
            .to_str()?
            .to_owned())
    };
    // SDK-owned lists are copied before releasing the library and handles.
    unsafe {
        match name {
            "bladerf" => {
                let free = api!(lib,"bladerf_free_device_list",(*mut BladeInfo)->());
                let mut list = null_mut();
                let n = api!(lib,"bladerf_get_device_list",(*mut *mut BladeInfo)->i32)(&mut list);
                if n == -7 || n == 0 {
                    return Ok(vec![]);
                }
                ensure!(n > 0 && !list.is_null(), "bladeRF list failed ({n})");
                let out = std::slice::from_raw_parts(list, n.min(256) as usize)
                    .iter()
                    .map(|d| entry(&d.serial))
                    .collect();
                free(list);
                out
            }
            "limesdr" => {
                // LMS_GetDeviceList has no capacity argument. Reserve space for hotplug too.
                let list = api!(lib,"LMS_GetDeviceList",(*mut [u8;256])->i32);
                let count = list(null_mut());
                ensure!(
                    (0..=4096).contains(&count),
                    "Invalid LimeSuite device count"
                );
                let mut buf = vec![[0; 256]; 4096];
                let n = list(buf.as_mut_ptr());
                ensure!((0..=4096).contains(&n), "LimeSuite enumeration failed");
                buf[..n as usize].iter().map(|a| entry(a)).collect()
            }
            "usrp" => {
                let mut v = null_mut();
                let free = api!(lib,"uhd_string_vector_free",(*mut Handle)->i32);
                status(
                    api!(lib,"uhd_string_vector_make",(*mut Handle)->i32)(&mut v),
                    "UHD list",
                )?;
                let out = (|| {
                    status(
                        api!(lib,"uhd_usrp_find",(Str,*mut Handle)->i32)(c"".as_ptr(), &mut v),
                        "USRP discovery",
                    )?;
                    let mut count = 0;
                    status(
                        api!(lib,"uhd_string_vector_size",(Handle,*mut usize)->i32)(v, &mut count),
                        "USRP count",
                    )?;
                    let at = api!(lib,"uhd_string_vector_at",(Handle,usize,*mut u8,usize)->i32);
                    (0..count.min(256))
                        .map(|i| {
                            let mut buf = [0; 4096];
                            status(at(v, i, buf.as_mut_ptr(), buf.len()), "USRP address")?;
                            entry(&buf)
                        })
                        .collect()
                })();
                free(&mut v);
                out
            }
            _ => bail!("Unsupported discovery"),
        }
    }
}
#[cfg(not(target_os = "android"))]
fn perseus_list() -> Result<Vec<String>> {
    let lib = super::receivers::perseus_lib()?;
    // SAFETY: use the SDK's zero-based ordering and release the enumeration session.
    unsafe {
        let exit = api!(lib,"perseus_exit",()->i32);
        let count = api!(lib,"perseus_init",()->i32)();
        ensure!(count >= 0, "Perseus discovery failed ({count})");
        exit();
        ensure!(count <= 256, "Unexpected Perseus count");
        Ok((0..count).map(|i| format!("Perseus {i}")).collect())
    }
}
#[cfg(not(target_os = "android"))]
fn pluto_list() -> Result<Vec<String>> {
    let lib = super::synchronous::library("plutosdr")?;
    // SAFETY: libiio 0.x owns the strings and list until list_free. Resolve
    // cleanup first, copy the URIs, and destroy the scanner on every return.
    unsafe {
        let destroy = api!(lib,"iio_scan_context_destroy",(Handle)->());
        let free = api!(lib,"iio_context_info_list_free",(*mut Handle)->());
        let scan = api!(lib,"iio_scan_context_get_info_list",(Handle,*mut *mut Handle)->isize);
        let uri = api!(lib,"iio_context_info_get_uri",(Handle)->Str);
        let description = api!(lib,"iio_context_info_get_description",(Handle)->Str);
        let ctx = api!(lib,"iio_create_scan_context",(Str,u32)->Handle)(c"usb".as_ptr(), 0);
        ensure!(!ctx.is_null(), "Cannot create IIO scanner");
        let mut list = null_mut();
        let n = scan(ctx, &mut list);
        let mut found = Vec::new();
        if (1..=4096).contains(&n) && !list.is_null() {
            for &info in std::slice::from_raw_parts(list, n as usize) {
                if info.is_null() {
                    continue;
                }
                let (id, desc) = (uri(info), description(info));
                if id.is_null() || desc.is_null() {
                    continue;
                }
                let model = std::ffi::CStr::from_ptr(desc)
                    .to_string_lossy()
                    .to_lowercase();
                if (model.contains("pluto") || model.contains("ad936"))
                    && let Ok(key) = std::ffi::CStr::from_ptr(id).to_str()
                    && key.starts_with("usb:")
                {
                    found.push(key.to_owned());
                }
            }
        }
        if n >= 0 && !list.is_null() {
            free(list);
        }
        destroy(ctx);
        ensure!((0..=4096).contains(&n), "IIO discovery failed ({n})");
        Ok(found)
    }
}
#[cfg(any(not(target_os = "android"), test))]
fn rfnm_row(row: &[u8; 100]) -> Result<String> {
    let decode = |b: &[u8]| -> Result<String> {
        Ok(std::ffi::CStr::from_bytes_until_nul(b)?
            .to_str()?
            .to_owned())
    };
    let id = decode(&row[..64])?;
    let board = decode(&row[64..96])?;
    let (slot, ch, path) = (row[96], row[97], row[98]);
    ensure!(
        slot <= 1
            && ch < 8
            && !id.is_empty()
            && !id.chars().chain(board.chars()).any(char::is_control),
        "Invalid RFNM path"
    );
    ensure!(path <= 8, "Invalid RFNM antenna");
    let port = [
        "SMA A", "SMA B", "SMA C", "SMA D", "SMA E", "SMA F", "SMA G", "SMA H", "Embedded",
    ][path as usize];
    let slot = if slot == 0 { "Primary" } else { "Secondary" };
    let preferred = if row[99] == 1 { " (preferred)" } else { "" };
    Ok(format!(
        "{id}\t{ch}\t{path}\t{slot} {board}  {port}{preferred}"
    ))
}
#[cfg(not(target_os = "android"))]
fn rfnm_paths() -> Result<Vec<String>> {
    let lib = load(&[
        "libsdr_rs_rfnm.so",
        "libsdr_rs_rfnm.dylib",
        "sdr_rs_rfnm.dll",
    ])?;
    let mut data = vec![[0u8; 100]; 512];
    // SAFETY: each row is exactly 100 bytes with byte alignment in drivers/rfnm.cpp.
    let n = unsafe {
        api!(lib,"sdr_rfnm_list_v1",(*mut u8,u32)->i32)(data.as_mut_ptr().cast(), data.len() as u32)
    };
    ensure!((0..=512).contains(&n), "RFNM discovery failed");
    data[..n as usize].iter().map(rfnm_row).collect()
}
#[cfg(not(target_os = "android"))]
fn desktop(name: &str) -> Result<Vec<String>> {
    match name {
        "dlcr" => {
            let lib = load(&["libdlcr.so", "libdlcr.dylib", "dlcr.dll"])?;
            // libdlcr 0.3 dlcr_info_t holds a 16 byte serial plus NUL.
            type Info = [u8; 17];
            let mut list = std::ptr::null_mut();
            // SAFETY: library allocates the list and retains ownership until free.
            unsafe {
                let free = api!(lib,"dlcr_free_device_list",(*mut Info)->());
                let n = api!(lib,"dlcr_list_devices",(*mut *mut Info)->i32)(&mut list);
                ensure!(
                    n >= 0 && (n == 0 || !list.is_null()),
                    "Dragon Labs discovery failed"
                );
                let rows = (0..n.min(1024))
                    .map(|i| {
                        Ok(
                            std::ffi::CStr::from_bytes_until_nul(&*list.add(i as usize))?
                                .to_str()?
                                .to_owned(),
                        )
                    })
                    .collect();
                if !list.is_null() {
                    free(list);
                }
                return rows;
            }
        }
        "rfnm" => return rfnm_paths(),
        "sdrplay" => return super::sdrplay::enumerate(),
        "perseus" => return perseus_list(),
        "plutosdr" => return pluto_list(),
        _ => {}
    }
    if matches!(name, "bladerf" | "usrp" | "limesdr") {
        return devices(name);
    }
    if name == "fobossdr" {
        let lib = super::receivers::fobos_lib()?;
        let mut ids = vec![0u8; 65536];
        let n = unsafe { api!(lib,"fobos_rx_list_devices",(*mut u8)->i32)(ids.as_mut_ptr()) };
        ensure!(n >= 0, "Fobos list failed");
        return Ok(std::ffi::CStr::from_bytes_until_nul(&ids)?
            .to_str()?
            .split_whitespace()
            .take(n as usize)
            .map(str::to_owned)
            .collect());
    }
    if name == "rtlsdr" {
        let lib = load(&["librtlsdr.so.0", "librtlsdr.0.dylib", "rtlsdr.dll"])?;
        unsafe {
            let n = api!(lib,"rtlsdr_get_device_count",()->u32)();
            let get = api!(lib,"rtlsdr_get_device_name",(u32)->Str);
            return (0..n.min(256))
                .map(|i| {
                    let ptr = get(i);
                    ensure!(!ptr.is_null(), "Invalid RTL device");
                    Ok(format!(
                        "{i} {}",
                        std::ffi::CStr::from_ptr(ptr).to_string_lossy()
                    ))
                })
                .collect();
        }
    }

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
                    "airspy"
                        | "airspyhf"
                        | "hydrasdr"
                        | "hackrf"
                        | "kcsdr"
                        | "usrp"
                        | "bladerf"
                        | "limesdr"
                        | "dlcr"
                        | "rfnm"
                        | "sdrplay"
                        | "plutosdr"
                        | "perseus"
                        | "fobossdr"
                        | "rtlsdr"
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
            if matches!(name, "sdrplay" | "plutosdr") {
                ui.selectable_value(selected, String::new(), "Default receiver");
            }
            for (id, dev) in self.devices.iter().enumerate() {
                if name == "rfnm" {
                    let mut fields = dev.splitn(4, '\t');
                    let (Some(serial), Some(channel), Some(path), Some(board)) = (
                        fields.next(),
                        fields.next().and_then(|s| s.parse::<u8>().ok()),
                        fields.next().and_then(|s| s.parse::<u8>().ok()),
                        fields.next(),
                    ) else {
                        continue;
                    };
                    let active = *selected == serial
                        && c.hardware.channel == channel
                        && c.hardware.rf_path == Some(path);
                    if ui
                        .selectable_label(active, format!("{serial}  {board}  CH {channel}"))
                        .clicked()
                    {
                        *selected = serial.to_string();
                        c.hardware.channel = channel;
                        c.hardware.rf_path = Some(path);
                    }
                } else if matches!(name, "fobossdr" | "rtlsdr" | "perseus") {
                    ui.selectable_value(&mut c.device, id, dev);
                } else {
                    ui.selectable_value(selected, dev.clone(), dev);
                }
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

#[test]
fn rfnm_checks_paths_and_bounded_text() {
    let mut row = [0u8; 100];
    row[..3].copy_from_slice(b"ABC");
    row[64..68].copy_from_slice(b"Test");
    row[96..].copy_from_slice(&[1, 3, 2, 1]);
    assert_eq!(
        rfnm_row(&row).unwrap(),
        "ABC\t3\t2\tSecondary Test  SMA C (preferred)"
    );
    row[98] = 10;
    assert!(rfnm_row(&row).is_err());
    row[98] = 0;
    row[3..64].fill(1);
    assert!(rfnm_row(&row).is_err());
}

/// Query only the selected RX channel. UHD owns all temporary handles.
pub(crate) fn usrp_menu(c: &SourceConfig) -> Result<crate::remote::DeviceMenu> {
    use crate::remote::DeviceMenu;
    let h = &c.hardware;
    ensure!(
        h.uhd_slot.is_empty(),
        "Select a numeric RX channel to inspect its controls"
    );
    let ch = h.channel as usize;
    let args = std::ffi::CString::new(if h.serial.is_empty() || h.serial.contains('=') {
        h.serial.clone()
    } else {
        format!("serial={}", h.serial)
    })?;
    let lib = load(&["libuhd.so", "libuhd.dylib", "uhd.dll"])?;
    // SAFETY: UHD C API. Lookup the destructor before allocating each handle.
    unsafe {
        let mut dev = null_mut();
        let close = api!(lib,"uhd_usrp_free",(*mut Handle)->i32);
        status(
            api!(lib,"uhd_usrp_make",(*mut Handle,Str)->i32)(&mut dev, args.as_ptr()),
            "USRP open",
        )?;
        let result = (|| -> Result<DeviceMenu> {
            let mut count = 0;
            status(
                api!(lib,"uhd_usrp_get_rx_num_channels",(Handle,*mut usize)->i32)(dev, &mut count),
                "USRP channels",
            )?;
            ensure!(ch < count, "RX channel unavailable");
            let list = |clock: bool| -> Result<Vec<String>> {
                let free = api!(lib,"uhd_string_vector_free",(*mut Handle)->i32);
                let mut vec = null_mut();
                status(
                    api!(lib,"uhd_string_vector_make",(*mut Handle)->i32)(&mut vec),
                    "UHD list",
                )?;
                let values = (|| -> Result<Vec<String>> {
                    let rc = if clock {
                        api!(lib,"uhd_usrp_get_clock_sources",(Handle,usize,*mut Handle)->i32)(
                            dev, 0, &mut vec,
                        )
                    } else {
                        api!(lib,"uhd_usrp_get_rx_antennas",(Handle,usize,*mut Handle)->i32)(
                            dev, ch, &mut vec,
                        )
                    };
                    status(rc, "USRP options")?;
                    let mut size = 0;
                    status(
                        api!(lib,"uhd_string_vector_size",(Handle,*mut usize)->i32)(vec, &mut size),
                        "USRP option count",
                    )?;
                    let get = api!(lib,"uhd_string_vector_at",(Handle,usize,*mut u8,usize)->i32);
                    (0..size.min(128))
                        .map(|i| {
                            let mut buf = [0; 256];
                            status(get(vec, i, buf.as_mut_ptr(), buf.len()), "USRP option")?;
                            Ok(std::ffi::CStr::from_bytes_until_nul(&buf)?
                                .to_str()?
                                .to_owned())
                        })
                        .collect()
                })();
                free(&mut vec);
                values
            };
            let mut menu = DeviceMenu {
                antennas: list(false)?,
                clocks: list(true)?,
                ..Default::default()
            };
            let free = api!(lib,"uhd_meta_range_free",(*mut Handle)->i32);
            let mut ranges = null_mut();
            status(
                api!(lib,"uhd_meta_range_make",(*mut Handle)->i32)(&mut ranges),
                "UHD ranges",
            )?;
            let ranges_result = (|| -> Result<()> {
                for rates in [false, true] {
                    let rc = if rates {
                        api!(lib,"uhd_usrp_get_rx_rates",(Handle,usize,Handle)->i32)(
                            dev, ch, ranges,
                        )
                    } else {
                        api!(lib,"uhd_usrp_get_rx_bandwidth_range",(Handle,usize,Handle)->i32)(
                            dev, ch, ranges,
                        )
                    };
                    status(rc, "USRP limits")?;
                    let mut n = 0;
                    status(
                        api!(lib,"uhd_meta_range_size",(Handle,*mut usize)->i32)(ranges, &mut n),
                        "UHD ranges",
                    )?;
                    let get = api!(lib,"uhd_meta_range_at",(Handle,usize,*mut [f64;3])->i32);
                    for i in 0..n.min(512) {
                        let mut r = [0.; 3];
                        status(get(ranges, i, &mut r), "UHD range")?;
                        DeviceMenu::values(
                            if rates {
                                &mut menu.rates
                            } else {
                                &mut menu.widths
                            },
                            r[0],
                            r[1],
                            r[2],
                            if rates {
                                c.rate
                            } else {
                                h.rf_filter.unwrap_or(c.rate)
                            },
                        );
                    }
                }
                Ok(())
            })();
            free(&mut ranges);
            ranges_result?;
            menu.rates
                .retain(|hz| crate::source::validate_rate(*hz).is_ok());
            Ok(menu)
        })();
        close(&mut dev);
        result
    }
}

/// Query the selected device while reception is stopped. Never start RX or
/// change its tuning just to populate a rate selector.
#[cfg(not(target_os = "android"))]
pub(crate) fn air_rates(c: &SourceConfig) -> Result<Vec<u32>> {
    let name = c.address.as_str();
    ensure!(
        matches!(name, "airspy" | "airspyhf" | "hydrasdr"),
        "Expected an Airspy-family receiver"
    );
    let lib = super::callback::library(name)?;
    let serial = (!c.hardware.serial.is_empty())
        .then(|| u64::from_str_radix(c.hardware.serial.trim_start_matches("0x"), 16))
        .transpose()?;
    // SAFETY: same handle ABI as callback::open. The first call requests
    // the count, the second supplies exactly that many u32 slots.
    unsafe {
        let close = api!(lib,format!("{name}_close"),(Handle)->i32);
        let query = api!(lib,format!("{name}_get_samplerates"),(Handle,*mut u32,u32)->i32);
        let mut dev = null_mut();
        let exit = if name == "airspy" {
            let exit = api!(lib,"airspy_exit",()->i32);
            status(api!(lib,"airspy_init",()->i32)(), "Airspy init")?;
            Some(exit)
        } else {
            None
        };
        let result = (|| -> Result<Vec<u32>> {
            let rc = if let Some(sn) = serial {
                api!(lib,format!("{name}_open_sn"),(*mut Handle,u64)->i32)(&mut dev, sn)
            } else {
                api!(lib,format!("{name}_open"),(*mut Handle)->i32)(&mut dev)
            };
            if rc != 0 {
                dev = null_mut();
                bail!("Open {name} for rate discovery returned {rc}")
            }
            ensure!(!dev.is_null(), "Missing receiver handle");
            let mut count = 0u32;
            status(query(dev, &mut count, 0), "Read sample rate count")?;
            ensure!(
                (1..=256).contains(&count),
                "Invalid sample rate count {count}"
            );
            let mut rates = vec![0; count as usize];
            status(query(dev, rates.as_mut_ptr(), count), "Read sample rates")?;
            rates.retain(|v| crate::source::validate_rate(*v).is_ok());
            rates.sort_unstable();
            rates.dedup();
            ensure!(!rates.is_empty(), "No supported sample rates");
            Ok(rates)
        })();
        if !dev.is_null() {
            close(dev);
        }
        if let Some(exit) = exit {
            exit();
        }
        result
    }
}
