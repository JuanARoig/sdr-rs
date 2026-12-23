use super::*;
use std::path::Path;

#[derive(Default)]
pub(super) struct Panel {
    pub locked: bool,
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    pub folder: Option<(Instant, String)>,
    pub center: u64,
    reference: u64,
    measured: u64,
    last: Option<(Instant, PathBuf, Option<u64>)>,
    task: Option<std::thread::JoinHandle<(PathBuf, Option<u64>)>>,
}
#[cfg(unix)]
fn free(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL-terminated and statvfs initializes the output on success.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    u64::try_from(u128::from(info.f_bavail) * u128::from(info.f_frsize)).ok()
}
#[cfg(windows)]
fn free(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            avail: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let dir: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // SAFETY: terminated UTF-16 path, one writable result and two optional outputs.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            dir.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(bytes)
}
fn remaining(bytes: u64, per_second: u64) -> String {
    let s = bytes / per_second.max(1);
    format!("{}h {:02}m", s / 3600, s % 3600 / 60)
}
fn correction(reference: u64, measured: u64, old: i32) -> Option<i32> {
    if measured == 0 || reference == 0 {
        return None;
    }
    let ppm = ((reference as f64 - measured as f64) * (1e6 + old as f64) / measured as f64).round()
        + old as f64;
    (-488.0..=488.0).contains(&ppm).then_some(ppm as i32)
}
fn carrier(b: &[f32], center: u64, rate: u32, reference: u64) -> Option<u64> {
    if b.len() < 8 || rate == 0 || reference == 0 {
        return None;
    }
    let bin = rate as f64 / b.len() as f64;
    let mid = (reference as f64 - center as f64) / bin + b.len() as f64 / 2.;
    if !(1.0..(b.len() - 1) as f64).contains(&mid) {
        return None;
    }
    let rad = (5000. / bin).ceil() as usize;
    let left = (mid as usize).saturating_sub(rad).max(1);
    let right = (mid as usize + rad).min(b.len() - 2);
    let i = (left..=right)
        .filter(|i| i.abs_diff(b.len() / 2) > 1)
        .max_by(|a, c| b[*a].total_cmp(&b[*c]))?;
    let (l, p, r) = (b[i - 1], b[i], b[i + 1]);
    if !p.is_finite()
        || p <= l
        || p <= r
        || p - b[left..=right].iter().sum::<f32>() / ((right - left + 1) as f32) < 10.
    {
        return None;
    }
    let delta = 0.5 * (l - r) / (l - 2. * p + r);
    Some((center as f64 + (i as f64 + delta as f64 - b.len() as f64 / 2.) * bin).round() as u64)
}
impl Radio {
    pub(super) fn calibration_ui(&mut self, ui: &mut egui::Ui) {
        let waiting = self.waiting_usb();
        let src = &mut self.prefs.settings.source;
        if !matches!(src.kind, Input::Rtl | Input::RtlTcp) {
            return;
        }
        ui.collapsing("Calibrate frequency", |ui| {
            let panel = &mut self.tools.field;
            ui.small("Tune near a known unmodulated carrier, away from the center spike.");
            ui.small("Measure while receiving, then stop to apply.");
            ui.add(
                egui::DragValue::new(&mut panel.reference)
                    .prefix("Known ")
                    .suffix(" Hz"),
            );
            let measure = egui::Button::new("Measure peak within 5 kHz");
            if ui.add_enabled(self.session.is_some(), measure).clicked() {
                panel.measured =
                    carrier(&self.scope.bins, panel.center, self.rate, panel.reference)
                        .unwrap_or(0);
                if panel.measured == 0 {
                    self.note = "No clear peak near that frequency".into();
                }
            }
            ui.add(
                egui::DragValue::new(&mut panel.measured)
                    .prefix("Measured ")
                    .suffix(" Hz"),
            );
            if let Some(ppm) = correction(panel.reference, panel.measured, src.ppm) {
                let apply = egui::Button::new(format!("Apply {ppm} ppm"));
                if ui
                    .add_enabled(self.session.is_none() && !waiting, apply)
                    .clicked()
                {
                    src.ppm = ppm;
                    panel.measured = 0;
                }
            } else if panel.measured > 0 {
                ui.small("Check both frequencies. Correction must be within 488 ppm.");
            }
        });
    }
    pub(super) fn space_ui(&mut self, ui: &mut egui::Ui) {
        let panel = &mut self.tools.field;
        let dir = Path::new(&self.prefs.record_dir);
        if panel.task.as_ref().is_some_and(|t| t.is_finished()) {
            panel.last = panel
                .task
                .take()
                .unwrap()
                .join()
                .ok()
                .map(|(p, n)| (Instant::now(), p, n));
        }
        if panel.task.is_none()
            && panel
                .last
                .as_ref()
                .is_none_or(|(t, p, _)| p != dir || t.elapsed().as_secs() >= 5)
        {
            let p = dir.to_path_buf();
            panel.task = std::thread::Builder::new()
                .spawn(move || {
                    let n = free(&p);
                    (p, n)
                })
                .ok();
        }
        if let Some((_, p, n)) = &panel.last
            && p == dir
        {
            if let Some(n) = n {
                let r = self.prefs.settings.recording;
                let audio = u64::from(r.audio_rate)
                    * u64::from(r.audio.bits() / 8)
                    * if r.mono { 1 } else { 2 };
                let iq = u64::from(self.rate) * u64::from(r.iq.bits() / 8) * 2;
                let a = remaining(*n, audio);
                let b = remaining(*n, iq);
                ui.small(format!(
                    "{:.2} GiB free   Audio {a}   I/Q {b}",
                    *n as f64 / 1073741824.
                ));
                if self.recording.audio.is_some() && self.recording.iq.is_some() {
                    ui.small(format!("Combined {}", remaining(*n, audio + iq)));
                }
            } else {
                ui.small("Free space unknown");
            }
        }
    }
}
#[test]
fn known_reference_and_storage() {
    assert_eq!(correction(100000000, 99999000, 0), Some(10));
    assert_eq!(correction(100000000, 100001000, 4), Some(-6));
    assert_eq!(correction(100000000, 0, 0), None);
    assert_eq!(correction(100000000, 130000000, 0), None);
    let mut spectrum = vec![-90.; 1024];
    spectrum[512] = 0.;
    spectrum[612] = -22.;
    assert_eq!(
        carrier(&spectrum, 99900000, 1024000, 100000000),
        Some(100000000)
    );
    assert_eq!(remaining(192000 * 3600, 192000), "1h 00m");
}
