use super::*;
use crate::engine::Tuning;
use anyhow::{Result, ensure};
use egui::{Button, DragValue, Slider, Ui};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Serialize, Deserialize)]
struct Portable {
    version: u8,
    tuning: Tuning,
    library: bookmarks::Library,
    theme: u8,
    scan: ScanRange,
    recording: crate::sink::RecordOptions,
}
impl Portable {
    fn export(p: &Preferences) -> Self {
        let mut tuning = p.settings.tuning.clone();
        for v in &mut tuning.vfos {
            v.output.clear();
            v.port_device = None;
        }
        Self {
            version: 1,
            tuning,
            library: p.library.clone(),
            theme: p.theme.min(3),
            scan: p.scan_range,
            recording: p.settings.recording,
        }
    }
    fn apply(mut self, p: &mut Preferences) -> Result<()> {
        ensure!(
            self.version == 1 && self.theme < 4,
            "Unknown settings format"
        );
        let mut settings = p.settings.clone();
        // Never activate device-specific routes from an imported file.
        for channel in &mut self.tuning.vfos {
            channel.output.clear();
            channel.port_device = None;
        }
        ensure!(
            self.scan.step > 0
                && self.scan.start <= self.scan.stop
                && (1..=100).contains(&self.scan.passband_pct)
                && (100..=60_000).contains(&self.scan.dwell_ms)
                && self.scan.linger_ms <= 60_000
                && (ScanRange::MIN_THRESHOLD..=0.).contains(&self.scan.threshold),
            "Invalid scan range or timing"
        );
        settings.tuning = self.tuning;
        settings.recording = self.recording;
        settings.validate()?;
        ensure!(
            self.recording
                .vfo
                .is_none_or(|i| i < settings.tuning.vfos.len()),
            "Missing recording channel"
        );
        crate::sink::Recorders::default().configure(
            Paths::default(),
            settings.source.rate,
            self.recording,
        )?;
        self.library.migrate(&mut vec![]);
        for l in &self.library.lists {
            for b in &l.items {
                ensure!(
                    (b.mode.min_bandwidth()..=b.mode.max_bandwidth()).contains(&b.bw),
                    "Invalid bookmark bandwidth"
                );
            }
        }
        p.settings = settings;
        p.library = self.library;
        p.theme = self.theme;
        p.scan_range = self.scan;
        sync_colors(&mut p.colors, p.settings.tuning.vfos.len());
        Ok(())
    }
}
#[derive(Default, Serialize)]
struct Hit {
    mode: Option<Mode>,
    bw: u32,
    utc: String,
    hz: u64,
    peak: f32,
    seconds: f32,
    station: String,
}
struct Excursion {
    saved: Tuning,
    index: usize,
    next: u64,
    until: u64,
    priority: bool,
    probed: u64,
}
#[derive(Default)]
pub(super) struct Tools {
    pub health: crate::engine::Health,
    pub audio_ms: u64,
    pub monitor: crate::reception::Monitor,
    pub jump: Option<(PathBuf, u32)>,
    pub calls: Vec<u32>,
    pub call_hz: Vec<u64>,
    pub activity: String,
    pub call_clock: u64,
    marks: Vec<(u32, Option<(bool, u64)>)>,
    pub floor: Option<f32>,
    pub field: super::field::Panel,
    pub channel_hz: Vec<Option<u64>>,
    pub trigger_file: Option<PathBuf>,
    pub shift: (u32, bool, bool),
    pub history_hz: Option<u64>,
    pub history_ms: u32,
    tune_history: bool,
    history_target: Option<u64>,
    pub capturing: bool,
    pub reconnect: bool,
    pub retry: Option<(Instant, Box<crate::source::SourceConfig>)>,
    attempt: u32,
    pub satellite: super::orbit::Panel,
    #[cfg(not(target_os = "android"))]
    pub images: super::pictures::Panel,
    trigger_db: Option<f32>,
    pre: Option<u32>,
    tail: Option<u32>,
    rows: VecDeque<(u64, u64, Vec<u8>)>,
    seek: u32,
    portable: String,
    files: Vec<PathBuf>,
    selected: Option<PathBuf>,
    search: String,
    target: String,
    start: u64,
    end: u64,
    worker: Option<std::thread::JoinHandle<Result<String>>>,
    cancel: Arc<AtomicBool>,
    hits: VecDeque<Hit>,
    last: u64,
    open: bool,
    watch: Option<Excursion>,
    priority: Option<u64>,
    interval: Option<u32>,
}
impl Drop for Tools {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Tools {
    pub fn reset(&mut self) {
        self.channel_hz.clear();
        self.trigger_file = None;
        self.rows.clear();
        self.seek = 0;
        self.watch = None;
        self.last = 0;
        self.open = false;
        self.shift = (0, false, false);
        self.history_hz = None;
        self.history_ms = 0;
        self.history_target = None;
        self.tune_history = false;
        self.capturing = false;
    }
    pub(super) fn watching(&self) -> bool {
        self.watch.is_some()
    }
    pub fn failed(&mut self, samples: u64, source: &crate::source::SourceConfig) {
        if samples > 0 {
            self.attempt = 0;
        }
        let seconds = crate::monitor::retry(self.attempt);
        self.retry = (seconds > 0).then(|| {
            self.attempt += 1;
            (
                Instant::now() + Duration::from_secs(seconds),
                Box::new(source.clone()),
            )
        });
    }
    pub fn history(&mut self, bins: &[f32], n: u64, rate: u32, seconds: u32, center: u64) {
        if seconds == 0 || bins.is_empty() {
            self.rows.clear();
            return;
        }
        let t = n.saturating_mul(1000) / u64::from(rate.max(1));
        if self.rows.back().is_some_and(|r| t < r.0 + 100) {
            return;
        }
        let row = (0..256)
            .map(|i| {
                let a = i * bins.len() / 256;
                let b = ((i + 1) * bins.len() / 256).max(a + 1);
                ((bins[a..b].iter().copied().fold(-150f32, f32::max) + 115.) * 2.7) as u8
            })
            .collect();
        self.rows.push_back((t, center, row));
        while self
            .rows
            .front()
            .is_some_and(|row| row.0 + u64::from(seconds) * 1000 < t)
            || self.rows.len() > 601
        {
            self.rows.pop_front();
        }
    }
    fn task(&mut self, job: impl FnOnce() -> Result<String> + Send + 'static) {
        self.cancel.store(false, Ordering::Release);
        self.worker = Some(std::thread::spawn(job));
    }
    fn list(&mut self, dir: &Path) -> Result<()> {
        let mut files: Vec<_> = fs::read_dir(dir)?
            .flatten()
            .filter(|f| f.file_type().is_ok_and(|t| t.is_file()))
            .map(|f| f.path())
            .filter(|f| {
                matches!(
                    f.extension().and_then(|s| s.to_str()),
                    Some("wav" | "WAV" | "sigmf-meta" | "s")
                )
            })
            .take(10000)
            .collect();
        files.sort();
        files.reverse();
        self.files = files;
        self.selected = None;
        Ok(())
    }
    fn browser(&mut self, ui: &mut Ui, dir: &Path, live: bool) -> Result<Option<PathBuf>> {
        if ui.button("Refresh recordings").clicked() {
            self.list(dir)?;
        }
        ui.label("Search by filename");
        ui.text_edit_singleline(&mut self.search);
        let query = self.search.to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("files19")
            .max_height(144.)
            .show(ui, |ui| {
                for file in &self.files {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    if name.to_lowercase().contains(&query)
                        && ui
                            .selectable_label(self.selected.as_ref() == Some(file), &*name)
                            .clicked()
                    {
                        self.selected = Some(file.clone());
                        self.marks.clear();
                        if file
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
                        {
                            let side = file.with_extension("wav.marks");
                            if side
                                .metadata()
                                .is_ok_and(|m| m.is_file() && m.len() <= 12288)
                                && let Ok(s) = fs::read_to_string(side)
                            {
                                self.marks = s
                                    .lines()
                                    .take(256)
                                    .filter_map(|line| {
                                        let mut a = line.split_ascii_whitespace();
                                        let ms = a.next()?.parse().ok()?;
                                        let loss = match a.next() {
                                            None => None,
                                            Some(tag @ ("IQ" | "READ")) => {
                                                Some((tag == "IQ", a.next()?.parse().ok()?))
                                            }
                                            _ => return None,
                                        };
                                        a.next().is_none().then_some((ms, loss))
                                    })
                                    .collect();
                            }
                        }
                        self.target = file
                            .with_file_name(format!("copy-{name}"))
                            .display()
                            .to_string();
                        self.start = 0;
                        self.end = 0;
                    }
                }
            });
        if self.worker.is_some() {
            if ui.button("Stop preview").clicked() {
                self.cancel.store(true, Ordering::Relaxed);
            }
            return Ok(None);
        }
        let Some(src) = self.selected.clone() else {
            return Ok(None);
        };
        if src.extension().is_some_and(|x| x == "s") {
            ui.label("Open under Satellite and KG-STV images");
            return Ok(None);
        }
        if !self.marks.is_empty() {
            egui::ComboBox::from_label("Jump to marker")
                .selected_text(format!("{:.2} s", self.start as f64 / 1000.))
                .show_ui(ui, |ui| {
                    for (i, &(ms, loss)) in self.marks.iter().enumerate() {
                        if ui
                            .selectable_value(
                                &mut self.start,
                                u64::from(ms),
                                format!(
                                    "{}   {:.2} s{}",
                                    i + 1,
                                    ms as f64 / 1000.,
                                    match loss {
                                        None => String::new(),
                                        Some((true, n)) => format!("   {n} lost I/Q samples"),
                                        Some((false, 0)) => "   Input interrupted".into(),
                                        Some((false, ms)) => format!("   Slow input ({ms} ms)"),
                                    }
                                ),
                            )
                            .clicked()
                        {
                            self.end = 0;
                        }
                    }
                });
        }
        if ui.add_enabled(!live, Button::new("Open as I/Q")).clicked() {
            self.jump =
                (self.start > 0).then(|| (src.clone(), self.start.min(u64::from(u32::MAX)) as u32));
            return Ok(Some(src));
        }
        if src.extension().is_some_and(|x| x == "sigmf-meta") {
            return Ok(None);
        }
        let wav = hound::WavReader::open(&src)?;
        ui.label(format!(
            "{} Hz   {:.2} s",
            wav.spec().sample_rate,
            wav.duration() as f32 / wav.spec().sample_rate as f32
        ));
        ui.horizontal_wrapped(|ui| {
            ui.add(
                DragValue::new(&mut self.start)
                    .prefix("From ")
                    .suffix(" ms"),
            );
            ui.add(DragValue::new(&mut self.end).prefix("To ").suffix(" ms"));
        });
        ui.small("End 0 uses the rest of the file.");
        #[cfg(feature = "audio")]
        if ui
            .add_enabled(!live, Button::new("Preview audio"))
            .clicked()
        {
            let cancel = self.cancel.clone();
            let (a, b) = (self.start, self.end);
            self.task(move || {
                crate::archive::preview(&src, a, b, &cancel)?;
                Ok("Preview ended".into())
            });
            return Ok(None);
        }
        ui.label("New WAV path");
        ui.text_edit_singleline(&mut self.target);
        let dest = PathBuf::from(&self.target);
        if ui.add_enabled(!live, Button::new("Rename")).clicked() {
            ensure!(
                dest.extension().is_some_and(|e| e == "wav"),
                "Choose a WAV name"
            );
            let marks = src.with_extension("wav.marks");
            let moved = dest.with_extension("wav.marks");
            ensure!(
                !moved.try_exists()?,
                "A marker file already exists for the new name"
            );
            let attached = marks.try_exists()?;
            if attached {
                ensure!(
                    marks.symlink_metadata()?.is_file(),
                    "Expected a regular marker file"
                );
            }
            fs::hard_link(&src, &dest)?;
            if attached && let Err(e) = fs::hard_link(&marks, &moved) {
                let _ = fs::remove_file(&dest);
                return Err(e.into());
            }
            fs::remove_file(src)?;
            if attached {
                fs::remove_file(marks)?;
            }
            self.list(dir)?;
        } else if ui
            .add_enabled(!live, Button::new("Export selection"))
            .clicked()
        {
            let (a, b) = (self.start, self.end);
            self.task(move || {
                crate::archive::trim(&src, &dest, a, b)?;
                Ok(format!("Exported {}", dest.display()))
            });
        }
        Ok(None)
    }
    fn timeline(
        &mut self,
        ui: &mut Ui,
        iq: bool,
        index: usize,
        hz: u64,
        rate: u32,
    ) -> Option<Control> {
        let (delay, paused, _) = self.shift;
        let mut cmd = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if paused { "Resume" } else { "Pause audio" })
                .clicked()
            {
                cmd = Some(Control::Shift(delay, !paused));
            }
            if ui.button("Live").clicked() {
                cmd = Some(Control::Shift(0, false));
                self.seek = 0;
            }
            ui.label(format!("{:.1} s behind", delay as f32 / 1000.));
        });
        if ui
            .add_enabled(
                !self.calls.is_empty(),
                Button::new("Replay last transmission"),
            )
            .on_hover_text("Use squelch on channel 1. Returns to Live after replay.")
            .clicked()
        {
            cmd = Some(Control::ReplayCall);
        }
        if !self.calls.is_empty() {
            ui.collapsing("Recent transmissions", |ui| {
                for (index, &ms) in self.calls.iter().enumerate() {
                    let freq = self
                        .call_hz
                        .get(index)
                        .map_or_else(String::new, |hz| format!("{:.6} MHz ", *hz as f64 / 1e6));
                    let stamp = self.call_clock.saturating_sub(u64::from(ms));
                    ui.push_id(stamp, |ui| {
                        if ui
                            .button(format!("{freq}{:.1} s ago", f64::from(ms) / 1000.))
                            .clicked()
                        {
                            cmd = Some(Control::ReplayAt(stamp));
                        }
                    });
                }
            });
        }
        if iq {
            ui.checkbox(&mut self.tune_history, "Tune recorded I/Q")
                .on_hover_text("Select a signal in the history. Only the speaker output changes.");
            if self.tune_history {
                let freq = self.history_target.get_or_insert(hz);
                ui.add(DragValue::new(freq).suffix(" Hz").speed(100.));
                if ui
                    .add_enabled(self.history_ms >= 25, Button::new("Listen to I/Q"))
                    .clicked()
                {
                    cmd = Some(Control::TuneHistory(
                        index,
                        *freq,
                        if delay == 0 {
                            self.history_ms.min(5000)
                        } else {
                            delay
                        },
                    ));
                }
                ui.small(format!(
                    "{:.1} s of I/Q available at this center",
                    self.history_ms as f32 / 1000.
                ));
            }
        } else {
            self.tune_history = false;
        }
        let (Some(first), Some(last)) = (self.rows.front(), self.rows.back()) else {
            return cmd;
        };
        let span = (last.0 - first.0) as u32;
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width().max(1.), 128.),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0., Color32::BLACK);
        if span > 0 {
            let cursor = if response.hovered() {
                ui.input(|i| i.raw_scroll_delta.y)
            } else {
                0.
            };
            if cursor != 0. {
                self.seek = (self.seek as f32 + cursor * 20.).clamp(0., span as f32) as u32;
                cmd = Some(Control::Shift(self.seek, false));
            }
            if (response.clicked() || response.dragged())
                && let Some(pos) = response.interact_pointer_pos()
            {
                self.seek =
                    (((pos.y - rect.top()) / rect.height()).clamp(0., 1.) * span as f32) as u32;
                if !self.tune_history
                    && let Some(&ms) = self.calls.iter().min_by_key(|ms| ms.abs_diff(self.seek))
                    && ms.abs_diff(self.seek) <= span / 32
                {
                    self.seek = ms;
                }
                if self.tune_history {
                    let offset = ((pos.x - rect.left()) / rect.width() - 0.5) * rate as f32;
                    let target = self
                        .field
                        .center
                        .saturating_add_signed(offset.round() as i64);
                    self.history_target = Some(target);
                    let at = last.0.saturating_sub(u64::from(self.seek));
                    let row = self
                        .rows
                        .partition_point(|r| r.0 < at)
                        .min(self.rows.len() - 1);
                    if self.rows[row].1 == self.field.center
                        && self.seek <= self.history_ms
                        && self.seek >= 25
                    {
                        cmd = Some(Control::TuneHistory(index, target, self.seek));
                    }
                } else {
                    cmd = Some(Control::Shift(self.seek, false));
                }
            }
            let mut pixels = Vec::with_capacity(128 * 256);
            for y in 0..128 {
                let t = last.0 - u64::from(span) * y / 127;
                let i = self
                    .rows
                    .partition_point(|row| row.0 < t)
                    .min(self.rows.len() - 1);
                pixels.extend(self.rows[i].2.iter().map(|&v| {
                    Color32::from_rgb(
                        v.saturating_mul(2).saturating_sub(80),
                        v,
                        100u8.saturating_add(v / 2),
                    )
                }));
            }
            let texture = ui.ctx().load_texture(
                "Recorded spectrum",
                egui::ColorImage::new([256, 128], pixels),
                egui::TextureOptions::NEAREST,
            );
            painter.image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            for &ms in self.calls.iter().filter(|&&ms| ms <= span) {
                let y = rect.top() + rect.height() * ms as f32 / span as f32;
                painter.line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.left() + 18., y)],
                    (2., Color32::YELLOW),
                );
            }
            let y = rect.top() + delay.min(span) as f32 / span as f32 * rect.height();
            painter.hline(rect.x_range(), y, egui::Stroke::new(1_f32, Color32::YELLOW));
            let i = self
                .rows
                .partition_point(|row| row.0 < last.0.saturating_sub(delay as u64))
                .min(self.rows.len() - 1);
            ui.small(format!(
                "Center {} Hz. Click or scroll to hear that moment.",
                self.rows[i].1
            ));
            if ui
                .add(Slider::new(&mut self.seek, 0..=span).text("Rewind ms"))
                .changed()
            {
                cmd = Some(Control::Shift(self.seek, false));
            }
        }
        cmd
    }
}
impl Radio {
    pub(super) fn archive_ui(&mut self, ui: &mut Ui) {
        let live = self.session.is_some();
        let dir = PathBuf::from(&self.prefs.record_dir);
        if self.recording != Paths::default() && ui.button("Mark recording").clicked() {
            self.send(Control::MarkRecording);
        }
        ui.collapsing("Recording browser", |ui| {
            match self.tools.browser(ui, &dir, live) {
                Err(e) => self.note = e.to_string(),
                Ok(Some(p)) => {
                    let s = &mut self.prefs.settings;
                    if p.extension().is_some_and(|x| x == "sigmf-meta") {
                        match crate::archive::load(&p, &mut s.source) {
                            Ok(h) => s.tuning.center = h,
                            Err(e) => self.note = e.to_string(),
                        }
                    } else {
                        s.source.address = p.display().to_string();
                        s.source.kind = Input::Wav;
                        if let Some(h) = crate::source::recording_center(&s.source.address) {
                            s.tuning.center = h;
                        }
                    }
                }
                _ => (),
            }
        });
        if live && self.prefs.replay.seconds > 0 {
            ui.collapsing("Time shift and waterfall history", |ui| {
                let hz = dial(&self.prefs.settings.tuning, self.active);
                if let Some(cmd) =
                    self.tools
                        .timeline(ui, self.prefs.replay.iq, self.active, hz, self.rate)
                {
                    self.send(cmd);
                }
            });
        }
        ui.collapsing("Signal trigger and SigMF", |ui| {
            let threshold = *self.tools.trigger_db.get_or_insert(-45.);
            ui.add_enabled_ui(!self.tools.shift.2, |ui| {
                ui.add(
                    Slider::new(self.tools.trigger_db.as_mut().unwrap(), -140.0..=0.)
                        .text("Trigger dBFS"),
                );
                ui.add(Slider::new(self.tools.pre.get_or_insert(2), 0..=10).text("Pre-roll s"));
                ui.add(Slider::new(self.tools.tail.get_or_insert(2), 1..=60).text("Tail s"));
            });
            if ui
                .add_enabled(
                    live,
                    Button::new(if self.tools.shift.2 {
                        "Disarm trigger"
                    } else {
                        "Arm selected channel"
                    }),
                )
                .clicked()
            {
                self.send(Control::Trigger((!self.tools.shift.2).then(|| {
                    crate::monitor::Gate {
                        folder: dir.clone(),
                        index: self.active,
                        threshold,
                        pre: self.tools.pre.unwrap_or(2),
                        tail: self.tools.tail.unwrap_or(2),
                    }
                })));
            }
            if ui
                .add_enabled(
                    live,
                    Button::new(if self.tools.capturing {
                        "Stop SigMF"
                    } else {
                        "Record SigMF I/Q"
                    }),
                )
                .clicked()
            {
                self.send(Control::SigMf((!self.tools.capturing).then(|| {
                    dir.join(format!(
                        "capture-{}.sigmf-meta",
                        chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
                    ))
                })));
            }
        });
    }
    pub(super) fn portable_ui(&mut self, ui: &mut Ui) {
        ui.collapsing("Portable settings and bookmarks", |ui| {
            ui.label("Channels, bookmarks, theme, scanner and recorder settings");
            if self.tools.portable.is_empty() {
                self.tools.portable = Path::new(&self.prefs.record_dir)
                    .join("stations.json")
                    .display()
                    .to_string();
            }
            ui.text_edit_singleline(&mut self.tools.portable);
            picker::browse(ui, &mut self.tools.portable, false);
            if ui.button("Export to new file").clicked() {
                self.note = (|| -> Result<String> {
                    serde_json::to_writer_pretty(
                        fs::File::create_new(&self.tools.portable)?,
                        &Portable::export(&self.prefs),
                    )?;
                    Ok("Exported settings".into())
                })()
                .unwrap_or_else(|e| e.to_string());
            }
            if ui
                .add_enabled(self.session.is_none(), Button::new("Replace from file"))
                .clicked()
            {
                self.note = (|| -> Result<String> {
                    let f = fs::File::open(&self.tools.portable)?;
                    ensure!(f.metadata()?.len() <= 8 << 20, "File exceeds 8 MiB");
                    let p: Portable = serde_json::from_reader(f)?;
                    p.apply(&mut self.prefs)?;
                    self.active = 0;
                    style(ui.ctx(), self.prefs.theme, &self.themes);
                    Ok("Imported settings".into())
                })()
                .unwrap_or_else(|e| e.to_string());
            }
        });
    }
    pub(super) fn reconnect_ui(&mut self, ui: &mut Ui) {
        if matches!(
            self.prefs.settings.source.kind,
            Input::Rtl | Input::Native | Input::RtlTcp | Input::Sdrpp | Input::Spyserver
        ) {
            if ui
                .checkbox(
                    &mut self.tools.reconnect,
                    "Reconnect after signal source loss",
                )
                .changed()
            {
                self.tools.retry = None;
                self.tools.attempt = 0;
            }
            if self.tools.retry.is_some() && ui.button("Cancel reconnect").clicked() {
                self.tools.retry = None;
                self.tools.reconnect = false;
            }
        }
        ui.collapsing("Receiver diagnostics", |ui| {
            ui.label(format!("{} samples   {} S/s", self.samples, self.rate));
            if let Some((_, _, fps, lost)) = self.refresh {
                ui.label(format!("Display {fps:.1} FPS   {lost} skipped"));
            }
            ui.label(format!(
                "Throughput {:.2} Mbit/s   reconnect attempts {}",
                self.throughput, self.tools.attempt
            ));
            ui.collapsing("Compare antennas",|ui|{
                ui.small("Main channel, 30 seconds each. Use the same frequency, mode and gain. Range needs receiver coordinates.");
                let m=&mut self.tools.monitor.survey;
                ui.horizontal_wrapped(|ui|{
                    for (i,name) in ["Measure A","Measure B"].iter().enumerate(){
                        if ui.add_enabled(self.session.is_some()&&!m.running(),Button::new(*name)).clicked(){m.begin(i);}
                    }
                    if m.running() && ui.button("Cancel").clicked(){m.begin(2);}
                });
                ui.label(m.summary());
            });
            let monitor=&self.tools.monitor;
            if self.prefs.settings.source.kind==crate::source::Input::Rtl && self.prefs.settings.source.direct==crate::source::Direct::Off
                && let Some(gain)=monitor.advice{ui.small(format!("Suggested manual gain {gain:.1} dB"));}
            ui.collapsing("Signal history",|ui|{
                trend_chart(ui,&monitor.trend,"SNR","dB",|v|v.snr);
                trend_chart(ui,&monitor.trend,"Near full scale","%",|v|v.clip);
                trend_chart(ui,&monitor.trend,"Requested gain","dB",|v|v.gain);
                if monitor.trend.back().is_some_and(|p|p.messages>=0.){
                    trend_chart(ui,&monitor.trend,"ADS-B","msg/s",|v|v.messages);
                    trend_chart(ui,&monitor.trend,"Aircraft","",|v|v.aircraft);
                    trend_chart(ui,&monitor.trend,"Farthest","NM",|v|v.range_nm);
                }
            });
            let h = self.tools.health;
            ui.label(format!(
                "Near full scale {} I/Q pairs   reported lost {}",
                h.clipped, h.lost_iq
            ));
            if let Some(db) = h.auto_gain {
                ui.small(format!("Auto tuner gain {db:.1} dB"));
            } else if h.clipped > self.samples / 1000 {
                ui.small("Possible clipping. Reduce tuner gain.");
            }
            ui.label(format!(
                "Reads over 250 ms: {}   longest {} ms",
                h.stalls, h.longest_ms
            ));
            if h.stalls > 0 || h.lost_iq > 0 {
                ui.small("Check USB or network and try a lower sample rate.");
            }
            ui.label(format!(
                "Speaker frames missing {}   dropped {}",
                h.missing_audio, h.dropped_audio
            ));
            if h.missing_audio > 0 || h.dropped_audio > 0 {
                ui.small("If counts keep rising, lower the FFT rate or disable unused channels.");
            }
            if let Some(db) = self.tools.floor {
                ui.small(format!("Estimated full-band noise {db:.1} dBFS"));
            }
            for (i, l) in self.levels.iter().enumerate() {
                ui.label(format!(
                    "VFO {}   {l:.1} dBFS   SNR {:.1} dB",
                    i + 1,
                    self.scope.snr.get(i).copied().unwrap_or_default()
                ));
            }
            if ui.button("Check settings").clicked() {
                self.note = self
                    .prefs
                    .settings
                    .validate()
                    .map(|_| "Receiver settings valid".to_owned())
                    .unwrap_or_else(|e| e.to_string());
            }
        });
    }
}

fn dial(t: &Tuning, i: usize) -> u64 {
    t.vfos.get(i).map_or(t.center, |v| {
        t.center.saturating_add_signed(i64::from(v.offset))
    })
}
impl Radio {
    pub(super) fn current_sample(&self, i: usize) -> bool {
        crate::scan::current_sample(
            self.tools.channel_hz.get(i).copied().flatten(),
            dial(&self.prefs.settings.tuning, i),
        )
    }
    pub(super) fn tools_tick(&mut self, ctx: &egui::Context) {
        if self.tools.worker.as_ref().is_some_and(|j| j.is_finished()) {
            self.note = self
                .tools
                .worker
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("File worker failed")))
                .unwrap_or_else(|e| e.to_string());
        }
        if self.tools.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        if let Some((at, expected)) = &self.tools.retry {
            if self.session.is_some() || **expected != self.prefs.settings.source {
                self.tools.retry = None;
            } else if !self.waiting_usb() {
                ctx.request_repaint_after(Duration::from_millis(250));
                if Instant::now() >= *at {
                    self.tools.retry = None;
                    let s = &mut self.prefs.settings;
                    s.source.bias_tee = false;
                    if self.tools.reconnect
                        && matches!(
                            s.source.kind,
                            Input::Rtl
                                | Input::Native
                                | Input::RtlTcp
                                | Input::Sdrpp
                                | Input::Spyserver
                        )
                    {
                        self.start();
                        if self.session.is_none() && !self.waiting_usb() {
                            self.tools.failed(0, &self.prefs.settings.source);
                        }
                    }
                }
            }
        }
        if self.session.is_none() || self.stopping {
            self.tools.watch = None;
            return;
        }
        let rate = u64::from(self.rate.max(1));
        let n = self.samples;
        if self.tools.last == n {
            return;
        }
        let dt = n.saturating_sub(self.tools.last) as f32 / rate as f32;
        self.tools.last = n;
        if self.tools.watch.as_ref().is_some_and(|w| {
            self.active != w.index
                || self.scanning_range
                || self.scan.is_some()
                || w.index >= self.prefs.settings.tuning.vfos.len()
                || dial(&self.prefs.settings.tuning, w.index) != w.probed
        }) {
            self.tools.watch = None;
        }
        if !self.current_sample(self.active) {
            self.tools.open = false;
            return;
        }
        let level = self.levels.get(self.active).copied().unwrap_or(-150.);
        let s = &mut self.prefs.settings;
        let hz = dial(&s.tuning, self.active);
        let heard = if self.scanning_range {
            self.scan_state
                .is_some_and(|(freq, state)| freq == hz && state == "Receiving")
        } else {
            (self.scan.is_some() || self.tools.watch.is_some()) && level >= self.prefs.scan_db
        };
        let service = self
            .details
            .get(self.active)
            .and_then(Option::as_ref)
            .map(|d| d.service.clone())
            .unwrap_or_default();
        if heard {
            if !self.tools.open || self.tools.hits.front().is_none_or(|hit| hit.hz != hz) {
                self.tools.hits.push_front(Hit {
                    mode: Some(s.tuning.vfos[self.active].mode),
                    bw: s.tuning.vfos[self.active].bandwidth,
                    utc: chrono::Utc::now().to_rfc3339(),
                    hz,
                    peak: level,
                    ..Default::default()
                });
                self.tools.hits.truncate(2000);
            }
            if let Some(hit) = self.tools.hits.front_mut() {
                hit.peak = hit.peak.max(level);
                hit.seconds += dt;
                if !service.is_empty() {
                    hit.station = service.clone();
                }
            }
        }
        self.tools.open = heard;
        if let Some(mut w) = self.tools.watch.take() {
            if n >= w.until {
                if w.priority {
                    let home = dial(&w.saved, w.index);
                    if w.probed != home && level >= self.prefs.scan_db {
                        w.until = n + rate / 2;
                    } else if w.probed != home {
                        s.tuning = w.saved.clone();
                        w.probed = home;
                        w.until = n + rate * u64::from(self.tools.interval.unwrap_or(5));
                    } else if select_frequency(
                        &mut s.tuning,
                        w.index,
                        w.next,
                        self.rate,
                        tunable(s.source.kind),
                    ) {
                        w.probed = w.next;
                        w.until = n + rate * 3 / 4;
                    } else {
                        self.note = "Priority channel outside capture".into();
                        return;
                    }
                } else {
                    if !service.is_empty() && level >= self.prefs.scan_db {
                        let items = &mut self.prefs.library.current_mut().items;
                        if !items.iter().any(|b| b.hz == hz && b.mode == Mode::WFM) {
                            items.push(Bookmark {
                                preset: None,
                                name: service,
                                hz,
                                mode: Mode::WFM,
                                bw: s.tuning.vfos[w.index].bandwidth,
                            });
                        }
                    } else if level >= self.prefs.scan_db && n < w.next {
                        self.tools.watch = Some(w);
                        return;
                    }
                    let plan = self.prefs.scan_range;
                    let Some(next) = hz
                        .checked_add(plan.step)
                        .filter(|x| *x > hz && *x <= plan.stop)
                    else {
                        s.tuning = w.saved;
                        self.note = "FM discovery finished".into();
                        return;
                    };
                    if !select_frequency(
                        &mut s.tuning,
                        w.index,
                        next,
                        self.rate,
                        tunable(s.source.kind),
                    ) {
                        s.tuning = w.saved;
                        self.note = "End of capture".into();
                        return;
                    }
                    w.probed = next;
                    w.until = n + rate / 2;
                    w.next = n + rate * 7;
                }
            }
            self.tools.watch = Some(w);
        }
    }
    fn history_action(&mut self, i: usize, save: bool) {
        if !save && !self.tools.field.unlocked() {
            return;
        }
        let h = &self.tools.hits[i];
        let b = Bookmark {
            preset: None,
            name: if h.station.is_empty() {
                format!("{} Hz", h.hz)
            } else {
                h.station.clone()
            },
            hz: h.hz,
            mode: h.mode.unwrap_or(Mode::NFM),
            bw: h.bw,
        };
        if save {
            let items = &mut self.prefs.library.current_mut().items;
            if !items.iter().any(|v| v.hz == b.hz && v.mode == b.mode) {
                items.push(b)
            }
        } else {
            self.scan = None;
            self.scanning_range = false;
            self.send(Control::Scan(None));
            let s = &mut self.prefs.settings;
            let can = self.session.is_none() || tunable(s.source.kind) || s.extra.rig_if != 0;
            if !tune_bookmark(
                &mut s.tuning,
                self.active,
                &b,
                self.rate,
                can,
                self.prefs.center_mode,
            ) {
                self.note = b.tune_error()
            }
        }
    }
    fn group_controls(&mut self, ui: &mut Ui) {
        let p = &mut self.prefs;
        let s = &mut p.settings;
        ui.checkbox(
            &mut s.extra.air_voice,
            "AM speech filter and longer squelch hold",
        );
        ui.label("Up to six channels in one capture. AM interrupts FM. Use CH for 8.33 or 25 kHz designators.");
        ui.horizontal_wrapped(|ui| {
            for (name, text) in &p.groups {
                if ui.selectable_label(*name == p.group_name, name).clicked() {
                    p.group_name = name.clone();
                    p.group_text = text.clone();
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut p.group_name)
                .hint_text("Airport or group")
                .char_limit(48),
        );
        ui.add(
            egui::TextEdit::multiline(&mut p.group_text)
                .desired_rows(3)
                .char_limit(2048)
                .hint_text("118.100 AM Tower\n118.110 CH Arrival\n118.350 AM Ground"),
        );
        let center = crate::aviation::midpoint(&p.group_text);
        let mut enabled = !s.extra.monitor_group.is_empty();
        if !p.group_text.trim().is_empty()
            && let Err(e) = &center
        {
            ui.label(e.to_string());
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    center.is_ok()
                        && !p.group_name.trim().is_empty()
                        && (p.groups.len() < 64 || p.groups.contains_key(&p.group_name)),
                    Button::new("Save"),
                )
                .clicked()
            {
                p.groups.insert(p.group_name.clone(), p.group_text.clone());
            }
            if ui
                .add_enabled(p.groups.contains_key(&p.group_name), Button::new("Remove"))
                .clicked()
            {
                p.groups.remove(&p.group_name);
            }
            if ui
                .add_enabled(center.is_ok(), Button::new("Tune midpoint"))
                .clicked()
                && let Ok(hz) = &center
            {
                s.tuning.center = *hz;
                s.source.center = *hz;
                if let Some(v) = s.tuning.vfos.first_mut() {
                    v.offset = 0;
                }
            }
        });
        ui.add_enabled_ui(enabled || center.is_ok(), |ui| {
            ui.checkbox(&mut enabled, "Monitor group instead of first channel");
        });
        if !enabled {
            s.extra.monitor_group.clear();
        } else {
            s.extra.monitor_group = p.group_text.clone();
            ui.add(Slider::new(&mut s.extra.group_gate, -119.0..=0.).text("Gate dBFS"));
            ui.label("Use a single enabled channel. Automatic squelch overrides the group gate.");
        }
    }
    pub(super) fn watch_ui(&mut self, ui: &mut Ui) {
        ui.collapsing("Airband and channel groups", |ui| {
            if self.session.is_some() && !self.tools.activity.is_empty() {
                ui.label(&self.tools.activity);
            }
            ui.add_enabled_ui(self.session.is_none(), |ui| self.group_controls(ui));
        });
        let live = self.tools.field.unlocked()
            && self.session.is_some()
            && !self.stopping
            && self.scan.is_none()
            && !self.scanning_range;
        if let Some(w) = &self.tools.watch {
            if ui
                .button(if w.priority {
                    "Stop priority checks"
                } else {
                    "Stop FM discovery"
                })
                .clicked()
            {
                self.prefs.settings.tuning = w.saved.clone();
                self.tools.watch = None;
            }
        } else {
            ui.add(Slider::new(&mut self.prefs.scan_db, -110.0..=0.).text("Hold dBFS"));
            let s = &mut self.prefs.settings;
            let plan = self.prefs.scan_range;
            if ui.add_enabled(live, Button::new("Find FM stations in range"))
                .on_hover_text("Save stations with a complete RDS name to the current bookmark list. Up to 7 s per signal.")
                .clicked()
            {
                let saved = s.tuning.clone();
                let v = &mut s.tuning.vfos[self.active];
                v.set_mode(Mode::WFM);
                v.decode_rds = true;
                v.disabled = false;
                if plan.start <= plan.stop && plan.step > 0 && select_frequency(
                    &mut s.tuning, self.active, plan.start, self.rate, tunable(s.source.kind),
                ) {
                    self.tools.watch = Some(Excursion {
                        saved,
                        index: self.active,
                        next: self.samples + self.rate as u64 * 7,
                        until: self.samples + self.rate as u64 / 2,
                        priority: false,
                        probed: plan.start,
                    });
                } else {
                    s.tuning = saved;
                    self.note = "Check the FM range and input".into();
                }
            }
            ui.add(
                DragValue::new(self.tools.priority.get_or_insert(99900000)).prefix("Priority Hz "),
            );
            if ui
                .add_enabled(live, Button::new("Monitor priority continuously"))
                .on_hover_text(
                    "Add a squelched receiver in the current bandwidth without retuning.",
                )
                .clicked()
            {
                match priority_vfo(
                    &s.tuning,
                    self.active,
                    self.tools.priority.unwrap(),
                    self.rate,
                ) {
                    Some(v) => {
                        self.prefs
                            .colors
                            .push(super::channel_color(s.tuning.vfos.len()));
                        s.tuning.vfos.push(v);
                    }
                    None => {
                        self.note =
                            "Select a different frequency inside the captured bandwidth.".into()
                    }
                }
            }
            ui.add(Slider::new(self.tools.interval.get_or_insert(5), 2..=60).text("Check every s"));
            if ui
                .add_enabled(live, Button::new("Check priority channel"))
                .clicked()
            {
                let saved = s.tuning.clone();
                let hz = dial(&saved, self.active);
                self.tools.watch = Some(Excursion {
                    saved,
                    index: self.active,
                    next: self.tools.priority.unwrap(),
                    until: self.samples,
                    priority: true,
                    probed: hz,
                });
            }
        }
        ui.collapsing("Scanner activity", |ui| {
            if ui.button("Export log").clicked() {
                let path = Path::new(&self.prefs.record_dir).join(format!(
                    "activity-{}.json",
                    chrono::Utc::now().timestamp_millis()
                ));
                self.note = match fs::File::create_new(&path).and_then(|f| {
                    serde_json::to_writer_pretty(f, &self.tools.hits).map_err(Into::into)
                }) {
                    Ok(()) => path.display().to_string(),
                    Err(e) => e.to_string(),
                };
            }
            if ui.button("Clear log").clicked() {
                self.tools.hits.clear();
            }
            egui::ScrollArea::vertical()
                .max_height(175.)
                .show(ui, |ui| {
                    let mut action = None;
                    for (i, h) in self.tools.hits.iter().enumerate() {
                        ui.push_id(i, |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        self.tools.field.unlocked(),
                                        egui::Button::new("Tune"),
                                    )
                                    .clicked()
                                {
                                    action = Some((i, false))
                                }
                                if ui.button("Bookmark").clicked() {
                                    action = Some((i, true))
                                }
                            })
                        });
                        ui.label(format!(
                            "{}   {} Hz   {}   {:.1} dBFS   {:.1} s",
                            h.utc, h.hz, h.station, h.peak, h.seconds
                        ));
                    }
                    if let Some((i, save)) = action {
                        self.history_action(i, save);
                    }
                });
        });
    }
}
#[test]
fn portable_ignores_machine_paths_and_network_destinations() -> Result<()> {
    let mut p = Preferences::default();
    p.settings.rigctl = "127.0.0.1:9999".into();
    p.record_dir = "private-dir".into();
    p.settings.tuning.center = 99900000;
    let data = serde_json::to_string(&Portable::export(&p))?;
    assert!(!data.contains("private-dir") && !data.contains("127.0.0.1"));
    let mut q = Preferences::default();
    serde_json::from_str::<Portable>(&data)?.apply(&mut q)?;
    assert_eq!(q.settings.tuning.center, 99900000);
    let mut incoming = Portable::export(&p);
    incoming.tuning.vfos[0].output = "other device".to_owned();
    incoming.apply(&mut q)?;
    assert!(q.settings.tuning.vfos[0].output.is_empty());
    let mut invalid = Portable::export(&p);
    invalid.tuning.center = 1;
    invalid.scan.step = 0;
    assert!(invalid.apply(&mut q).is_err());
    assert_eq!(q.settings.tuning.center, 99900000);
    Ok(())
}
#[test]
fn bounded_waterfall_and_retry() {
    let mut t = Tools::default();
    for i in 0..1000 {
        t.history(&[-44.; 256], i * 100, 1000, 15, 100);
    }
    assert_eq!(t.rows.len(), 151);
    for _ in 0..10 {
        t.retry = None;
        t.failed(0, &Default::default());
    }
    assert!(t.retry.is_none());
}
#[cfg(test)]
fn scan_fixture(id: &str) -> Result<(Radio, egui::Context, PathBuf)> {
    let ctx = egui::Context::default();
    let dir = std::env::temp_dir().join(format!("sdrrs-discovery-{id}-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let mut p = Preferences::default();
    p.settings.source.kind = Input::Rtl;
    p.settings.audio = false;
    fs::write(dir.join("receiver.json"), serde_json::to_vec(&p)?)?;
    let mut r = Radio::new(&ctx, dir.clone());
    // An active countdown must never launch a different receiver after an edit.
    r.tools.reconnect = true;
    r.tools.failed(0, &r.prefs.settings.source);
    r.prefs.settings.source.device += 1;
    r.tools_tick(&ctx);
    assert!(r.tools.retry.is_none() && r.session.is_none());
    r.session = Some(Session::start(
        Settings {
            audio: false,
            ..Default::default()
        },
        RunOptions {
            seconds: Some(0.02),
            ..Default::default()
        },
    ));
    r.rate = 1024000;
    r.levels = vec![-33.0];
    r.tools.channel_hz = vec![Some(dial(&r.prefs.settings.tuning, 0))];
    Ok((r, ctx, dir))
}

#[test]
fn stale_station_after_retune_cannot_create_log_entry_or_bookmark() -> Result<()> {
    let (mut r, ctx, dir) = scan_fixture("retune")?;
    let t = &mut r.prefs.settings.tuning;
    t.center = 99_900_000;
    t.vfos[0].offset = 0;
    let saved = t.clone();
    t.vfos[0].offset = -200_000;
    r.prefs.scan_range.stop = 99_700_000;
    r.tools.watch = Some(Excursion {
        saved,
        index: 0,
        next: 7_168_000,
        until: 512000,
        priority: false,
        probed: 99_700_000,
    });
    r.details = vec![Some(crate::rds::Details {
        service: "KISS99.9".into(),
        ..Default::default()
    })];
    // The UI has moved but both an old meter and the complete PS name are still queued.
    r.tools.channel_hz = vec![Some(99_900_000)];
    for n in [10240, 512000] {
        r.samples = n;
        r.tools_tick(&ctx);
    }
    assert!(r.tools.hits.is_empty());
    assert!(r.prefs.library.current().items.is_empty());
    assert!(r.tools.watch.is_some());
    r.tools.channel_hz[0] = Some(99_700_000);
    r.details[0] = None;
    r.levels[0] = -39.;
    r.samples += 102400;
    r.tools_tick(&ctx);
    let hit = &r.tools.hits[0];
    assert_eq!(
        (hit.hz, hit.station.as_str(), hit.peak, hit.seconds),
        (99_700_000, "", -39., 0.1)
    );
    r.details[0] = Some(crate::rds::Details {
        service: "Local FM".into(),
        ..Default::default()
    });
    r.samples += 102400;
    r.tools_tick(&ctx);
    assert_eq!(r.tools.hits[0].station, "Local FM");
    assert_eq!(r.prefs.library.current().items[0].name, "Local FM");
    drop(r);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn discovery_logs_once_and_priority_returns_after_silence() -> Result<()> {
    let (mut r, ctx, dir) = scan_fixture("priority")?;
    let saved = r.prefs.settings.tuning.clone();
    let home = dial(&saved, 0);
    r.prefs.scan_range.stop = home;
    r.details = vec![Some(crate::rds::Details {
        service: "KISS99.9".to_owned(),
        ..Default::default()
    })];
    for _ in 0..2 {
        r.tools.watch = Some(Excursion {
            saved: saved.clone(),
            index: 0,
            next: 0,
            until: 0,
            priority: false,
            probed: home,
        });
        r.samples += 512000;
        r.tools_tick(&ctx);
        assert!(r.tools.watch.is_none());
    }
    assert_eq!(
        r.prefs
            .library
            .current()
            .items
            .iter()
            .filter(|b| b.hz == home && b.name == "KISS99.9")
            .count(),
        1
    );
    let hit = &r.tools.hits[0];
    assert_eq!(
        (hit.hz, hit.peak, hit.seconds, hit.station.as_str()),
        (home, -33., 1., "KISS99.9")
    );
    assert!(chrono::DateTime::parse_from_rfc3339(&hit.utc).is_ok());
    let away = home + 200000;
    r.tools.watch = Some(Excursion {
        saved,
        index: 0,
        next: away,
        until: r.samples,
        priority: true,
        probed: home,
    });
    r.samples += 1024000;
    r.tools_tick(&ctx);
    assert_eq!(dial(&r.prefs.settings.tuning, 0), away);
    r.tools.channel_hz[0] = Some(away);
    r.details[0] = None;
    r.samples += 1024000;
    r.tools_tick(&ctx);
    assert_eq!(dial(&r.prefs.settings.tuning, 0), away);
    r.levels[0] = -91.;
    r.samples += 512000;
    r.tools_tick(&ctx);
    assert_eq!(dial(&r.prefs.settings.tuning, 0), home);
    r.prefs.settings.tuning.center += 1000;
    r.samples += 512000;
    r.tools_tick(&ctx);
    assert!(r.tools.watch.is_none());
    drop(r);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn activity_actions_use_saved_tuning_and_do_not_duplicate() -> Result<()> {
    let (mut r, _, dir) = scan_fixture("actions")?;
    let before = r.prefs.settings.tuning.clone();
    r.tools.hits.push_back(Hit {
        hz: 162450000,
        mode: Some(Mode::NFM),
        bw: 12500,
        station: "Test".into(),
        ..Default::default()
    });
    r.tools.field.locked = true;
    r.history_action(0, false);
    assert_eq!(r.prefs.settings.tuning, before);
    let n = r.prefs.library.current().items.len();
    r.history_action(0, true);
    r.history_action(0, true);
    assert_eq!(r.prefs.library.current().items.len(), n + 1);
    r.tools.field.locked = false;
    r.history_action(0, false);
    assert_eq!(dial(&r.prefs.settings.tuning, 0), 162450000);
    assert_eq!(r.prefs.settings.tuning.vfos[0].mode, Mode::NFM);
    drop(r);
    fs::remove_dir_all(dir)?;
    Ok(())
}

fn priority_vfo(t: &Tuning, index: usize, hz: u64, rate: u32) -> Option<Vfo> {
    let mut v = Vfo::for_mode(t.vfos.get(index)?.mode);
    v.offset = i32::try_from(i128::from(hz) - i128::from(t.center)).ok()?;
    v.auto_squelch = true;
    v.volume = t.vfos[index].volume;
    v.name = "Priority".into();
    (v.in_capture(rate) && !t.vfos.iter().any(|c| !c.disabled && c.offset == v.offset)).then_some(v)
}
#[test]
fn priority_stays_inside_capture_and_preserves_main() {
    let t = Tuning::default();
    let original = t.center;
    assert!(priority_vfo(&t, 0, original + 2_000_000, 1_024_000).is_none());
    assert!(priority_vfo(&t, 0, dial(&t, 0), 1_024_000).is_none());
    let v = priority_vfo(&t, 0, original + 150_000, 1_024_000).unwrap();
    assert!(v.auto_squelch);
    assert_eq!(t.center, original);
    assert_eq!(t.vfos.len(), 1);
}

fn trend_chart(
    ui: &mut Ui,
    history: &VecDeque<crate::reception::Point>,
    name: &str,
    unit: &str,
    get: fn(&crate::reception::Point) -> f32,
) {
    let Some(value) = history.back().map(get) else {
        return;
    };
    if value < 0. {
        ui.small(format!("{name} unavailable"));
        return;
    }
    let peak = history.iter().map(get).fold(0.01, f32::max);
    ui.label(format!("{name} {value:.2} {unit}"));
    let (r, _) = ui.allocate_exact_size(
        vec2(ui.available_width().max(1.), 28.),
        egui::Sense::hover(),
    );
    let mut last = None;
    for (i, v) in history.iter().rev().map(get).enumerate() {
        if v < 0. {
            last = None;
            continue;
        }
        let point = egui::pos2(
            r.right() - i as f32 * r.width() / 59.,
            r.bottom() - r.height() * v / peak,
        );
        if let Some(prev) = last {
            ui.painter()
                .line_segment([prev, point], (1.5, ui.visuals().text_color()));
        }
        last = Some(point);
    }
}
