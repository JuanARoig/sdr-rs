use super::*;
use crate::schedule::{Action, Repeat};

fn choice<T: Copy + std::fmt::Debug + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    current: &mut T,
    items: &[T],
) {
    egui::ComboBox::from_label(label)
        .selected_text(format!("{current:?}"))
        .show_ui(ui, |ui| {
            for &value in items {
                ui.selectable_value(current, value, format!("{value:?}"));
            }
        });
}
impl Radio {
    fn clip_controls(&mut self, ui: &mut egui::Ui) {
        let seconds = self.prefs.replay.seconds.max(1);
        ui.add(egui::Slider::new(&mut self.clip.end, 0..=seconds - 1).text("End (seconds ago)"));
        ui.add(
            egui::Slider::new(&mut self.clip.length, 0..=seconds - self.clip.end)
                .text("Length (0 = all)"),
        );
    }
    fn save_recent(&self, iq: bool) {
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f");
        let kind = if iq { "iq" } else { "audio" };
        let p = PathBuf::from(&self.prefs.record_dir).join(format!("replay-{kind}-{stamp}.wav"));
        self.send(Control::SaveExcerpt(iq, p, self.clip));
    }
    pub(super) fn replay_strip(&mut self, ui: &mut egui::Ui) {
        let (ms, paused, _) = self.tools.shift;
        ui.horizontal_wrapped(|ui| {
            if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
                self.send(Control::Shift(ms, !paused));
            }
            if ui.button("-5 s").clicked() {
                self.send(Control::Shift(ms.saturating_add(5000), false));
            }
            if ui.button("Live").clicked() {
                self.send(Control::Shift(0, false));
            }
            ui.menu_button("Save", |ui| {
                self.clip_controls(ui);
                for (iq, name) in [(false, "Audio"), (true, "I/Q")] {
                    if (!iq || self.prefs.replay.iq) && ui.button(name).clicked() {
                        self.save_recent(iq);
                        ui.close();
                    }
                }
            });
            if ms != 0 {
                ui.small(format!("-{:.1} s", ms as f32 / 1000.));
            }
            if let Some(hz) = self.tools.history_hz {
                ui.small(format!("I/Q {hz} Hz"));
            }
        });
    }
    pub(super) fn planning(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Instant replay", |ui| {
            let mut config = self.prefs.replay;
            let mut enabled = config.seconds > 0;
            if ui.checkbox(&mut enabled, "Keep recent audio").changed() {
                config.seconds = if enabled { 30 } else { 0 };
            }
            if enabled {
                ui.add(egui::Slider::new(&mut config.seconds, 15..=60).text("seconds"));
                ui.checkbox(&mut config.iq, "Also keep baseband I/Q");
            }
            let valid = match config.sizes(self.rate) {
                Ok((a, i)) => {
                    if enabled {
                        ui.label(format!(
                            "{:.1} MiB history",
                            (a * 4 + i * 2) as f64 / 1048576.
                        ));
                    }
                    true
                }
                Err(e) => {
                    ui.label(e.to_string());
                    false
                }
            };
            if config != self.prefs.replay {
                self.clip = Default::default();
                self.prefs.replay = config;
                self.send(Control::Replay(if valid {
                    config
                } else {
                    Default::default()
                }));
            }
            ui.add_enabled_ui(enabled && valid && self.session.is_some(), |ui| {
                self.clip_controls(ui);
                ui.horizontal_wrapped(|ui| {
                    for (iq, label) in [(false, "Save audio"), (true, "Save I/Q")] {
                        if (!iq || config.iq) && ui.button(label).clicked() {
                            self.save_recent(iq);
                        }
                    }
                });
            });
        });
        self.orbit_ui(ui);
        ui.collapsing("Schedule", |ui| {
            let mut remove = None;
            for (index, j) in self.prefs.jobs.iter().enumerate() {
                ui.push_id(index, |ui| {
                    ui.label(format!(
                        "{} {} {:?}  {} s\n{} Hz {:?}  VFO {}  {:?}",
                        j.start,
                        if j.utc { "UTC" } else { "local" },
                        j.repeat,
                        j.seconds,
                        j.hz,
                        j.mode,
                        j.vfo,
                        j.action
                    ));
                    ui.add_enabled_ui(!self.armed, |ui| {
                        ui.horizontal(|ui| {
                            if ui.button("Copy").clicked() {
                                self.draft_job = j.clone();
                            }
                            if ui.button("Remove").clicked() {
                                remove = Some(index);
                            }
                        });
                    });
                });
            }
            if let Some(i) = remove {
                self.prefs.jobs.remove(i);
            }
            if self.armed {
                ui.label("Armed until reception stops. Keep the receiver running.");
                if ui.button("Disarm and end job").clicked() {
                    self.armed = false;
                    self.send(Control::Schedule(vec![], PathBuf::new()));
                }
                return;
            }
            let j = &mut self.draft_job;
            if ui.button("Use current channel").clicked() {
                let t = &self.prefs.settings.tuning;
                if let Some(v) = t.vfos.get(self.active) {
                    j.vfo = self.active + 1;
                    j.mode = v.mode;
                    j.hz = t.center.saturating_add_signed(v.offset.into());
                }
            }
            ui.label("Start YYYY-MM-DD HH:MM");
            ui.text_edit_singleline(&mut j.start);
            ui.checkbox(&mut j.utc, "UTC");
            choice(
                ui,
                "Repeat",
                &mut j.repeat,
                &[Repeat::Once, Repeat::Daily, Repeat::Weekly],
            );
            ui.add(
                egui::DragValue::new(&mut j.seconds)
                    .range(1..=86400)
                    .suffix(" seconds"),
            );
            ui.add(
                egui::DragValue::new(&mut j.vfo)
                    .range(1..=self.prefs.settings.tuning.vfos.len())
                    .prefix("VFO "),
            );
            ui.add(egui::DragValue::new(&mut j.hz).speed(1000.).suffix(" Hz"));
            choice(ui, "Mode", &mut j.mode, &Mode::ALL);
            choice(
                ui,
                "Action",
                &mut j.action,
                &[Action::Tune, Action::Audio, Action::IQ, Action::Meteor],
            );
            if ui.button("Add job").clicked() {
                match j.validate() {
                    Ok(()) => self.prefs.jobs.push(j.clone()),
                    Err(e) => self.note = e.to_string(),
                }
            }
            if !self.prefs.jobs.is_empty() {
                ui.label("The first job takes priority. Scanning and manual recording take precedence. Pausing or retuning ends a job.");
                if ui
                    .button(if self.session.is_some() {
                        "Arm schedule"
                    } else {
                        "Arm and start receiver"
                    })
                    .clicked()
                {
                    let dir = PathBuf::from(&self.prefs.record_dir);
                    if let Some(e) = self.prefs.jobs.iter().find_map(|j| j.validate().err()) {
                        self.note = e.to_string();
                    } else if !dir.is_dir() {
                        self.note = "Choose an existing output directory".into();
                    } else {
                        self.armed = true;
                        if self.session.is_some() {
                            self.send(Control::Schedule(self.prefs.jobs.clone(), dir));
                        } else {
                            self.start();
                        }
                    }
                }
            }
        });
    }
}

pub(super) fn rate(ui: &mut egui::Ui, rate: &mut u32) {
    choice(
        ui,
        "WAV audio rate (Hz)",
        rate,
        &[
            8000, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 96000, 192000,
        ],
    );
    ui.small("Rates above 48 kHz use resampled audio.");
}
