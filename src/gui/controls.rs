use super::*;
#[cfg(feature = "audio")]
use crate::dsp::Route;
use crate::{sink::Encoding, source::Direct};
use egui::{Button, CollapsingHeader, ComboBox, DragValue, Slider, TextEdit, Ui};
use std::time::SystemTime;

const LABELS: [&str; 9] = [
    "Source",
    "Channel",
    "Recorder",
    "Range scanner",
    "Frequency manager",
    "Spectrum and waterfall",
    "Network and rig control",
    "Decoders",
    "Setup and plugins",
];
fn move_panel(order: &mut Vec<usize>, from: usize, to: usize, after: bool) {
    if from == to || !order.contains(&from) || !order.contains(&to) {
        return;
    }
    order.retain(|&id| id != from);
    if let Some(pos) = order.iter().position(|&id| id == to) {
        order.insert(pos + usize::from(after), from);
    }
}
// Stored keys refer to slots in the serialized receiver and recorder lists.
// Shift the keys and invalidate egui's cached header state in the same edit.
fn forget_panel(
    order: &mut Vec<String>,
    open: &mut std::collections::BTreeMap<String, bool>,
    epoch: &mut u64,
    kind: &str,
    removed: usize,
) {
    let translate = |key: String| {
        let Some(index) = key.strip_prefix(kind).and_then(|i| i.parse::<usize>().ok()) else {
            return Some(key);
        };
        match index.cmp(&removed) {
            std::cmp::Ordering::Less => Some(key),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(format!("{kind}{}", index - 1)),
        }
    };
    *order = std::mem::take(order)
        .into_iter()
        .filter_map(translate)
        .collect();
    *open = std::mem::take(open)
        .into_iter()
        .filter_map(|(key, v)| Some((translate(key)?, v)))
        .collect();
    *epoch = epoch.wrapping_add(1);
}
fn recorder_template_controls(
    ui: &mut Ui,
    job: &mut crate::options::RecorderProfile,
    tuning: &crate::engine::Tuning,
    dir: &str,
    note: &mut String,
) {
    field(ui, "WAV template", &mut job.template);
    ui.checkbox(&mut job.utc, "UTC time");
    ui.checkbox(&mut job.baseband, "Baseband file");
    if ui.button("Generate file name").clicked() {
        match crate::sink::recording_name_for(
            &job.template,
            job.utc,
            !job.baseband,
            tuning,
            job.options.vfo,
            SystemTime::now(),
        ) {
            Ok(name) => {
                let path = PathBuf::from(dir).join(name).to_string_lossy().into_owned();
                if job.baseband {
                    job.iq = path;
                } else {
                    job.audio = path;
                }
            }
            Err(e) => *note = e.to_string(),
        }
    }
}

fn field(ui: &mut Ui, label: &str, text: &mut String) {
    ui.label(label);
    ui.add(TextEdit::singleline(text).desired_width(ui.available_width()));
}
// Keep partial text out of the receiver settings. A rate change can move
// a VFO outside the capture, but only an offset edit should move the VFO.
fn rate_control(ui: &mut Ui, rate: &mut u32) -> egui::Response {
    ui.add(
        DragValue::new(rate)
            .range(8000..=crate::source::MAX_IQ_RATE)
            .update_while_editing(false)
            .speed(1000)
            .suffix(" S/s"),
    )
}

fn offset_control(ui: &mut Ui, offset: &mut i32, step: i32, rate: u32) {
    let mut requested = *offset;
    ui.add(
        DragValue::new(&mut requested)
            .speed(step)
            .update_while_editing(false)
            .suffix(" Hz"),
    );
    if requested != *offset {
        let half = (rate / 2) as i32;
        *offset = requested.clamp(-half, half);
    }
}

impl Radio {
    pub fn header(&mut self, ui: &mut Ui, compact: bool) {
        let tight = (cfg!(target_os = "android") && compact)
            || ui.available_width() < 430.
            || ui.ctx().screen_rect().height() < 350.;
        #[cfg(test)]
        self.transport_test.clear();
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if !compact && !tight {
                ui.label(
                    RichText::new("sdr-rs")
                        .strong()
                        .size(22.)
                        .color(ink(ui, MINT)),
                );
                ui.add_space(14.);
            }
            ui.toggle_value(&mut self.show_controls, "Controls");
            if self.last_manual.contains_key(&self.active)
                && ui
                    .add_enabled(
                        self.tools.field.unlocked()
                            && self.scan.is_none()
                            && !self.scanning_range
                            && !self.tools.watching(),
                        Button::new("Previous"),
                    )
                    .on_hover_text("Previous frequency (Backspace)")
                    .clicked()
            {
                self.previous()
            }
            let live = self.session.is_some() || self.waiting_usb();
            let text = if self.waiting_usb() {
                "Cancel USB"
            } else if self.stopping {
                "Stopping…"
            } else if live {
                "■  Stop"
            } else {
                "▶  Start"
            };
            let button = Button::new(RichText::new(text).strong().color(BG)).fill(if live {
                AMBER
            } else {
                MINT
            });
            let start = ui.add_enabled(!self.stopping, button);
            #[cfg(test)]
            self.transport_test.push(start.rect);
            if start.clicked() {
                if live {
                    self.stop();
                } else {
                    self.start();
                }
            }
            let s = &mut self.prefs.settings;
            let t = &mut s.tuning;
            let idle = t.vfos.len() == 1 && t.vfos[0].disabled;
            if tight {
                let mute = ui.toggle_value(&mut t.vfos[self.active].muted, "Mute");
                #[cfg(test)]
                self.transport_test.push(mute.rect);
                let _ = mute;
            }
            let mut channel_buttons = |ui: &mut Ui| {
                if idle {
                    ui.label("Spectrum only");
                } else if t.vfos.len() > 5 {
                    ComboBox::from_id_salt("receiver_selector")
                        .selected_text(t.vfos[self.active].label(self.active))
                        .show_ui(ui, |ui| {
                            ui.set_width(112.);
                            ui.spacing_mut().item_spacing.y = 3.;
                            for (i, receiver) in t.vfos.iter().enumerate() {
                                ui.selectable_value(&mut self.active, i, receiver.label(i));
                            }
                        });
                } else {
                    for (i, receiver) in t.vfos.iter().enumerate() {
                        let [r, g, b] = self.prefs.colors[i];
                        ui.selectable_value(
                            &mut self.active,
                            i,
                            RichText::new(receiver.label(i))
                                .color(ink(ui, Color32::from_rgb(r, g, b))),
                        );
                    }
                }
                if ui.button("+").on_hover_text("Add a receiver").clicked() {
                    if idle {
                        t.vfos[0].disabled = false;
                    } else {
                        self.active = t.vfos.len();
                        self.prefs.colors.push(channel_color(self.active));
                        t.vfos.push(Vfo {
                            offset: (self.rate as i32 / 8).min(60000),
                            ..Default::default()
                        });
                    }
                }
                if !idle
                    && !(live && s.extra.sdrpp_return.contains("audio"))
                    && self.recording == Paths::default()
                    && !s
                        .extra
                        .decoders
                        .iter()
                        .any(|j| live || j.decoder_vfo == self.active + 1)
                    && !s
                        .extra
                        .recorders
                        .iter()
                        .any(|j| live || j.options.vfo == Some(self.active))
                    && s.extra.iq_vfo != Some(self.active + 1)
                    && (s.extra.decoder == crate::decoder::Kind::Off
                        || s.extra.decoder_vfo != self.active + 1)
                    && !s
                        .extra
                        .streams
                        .iter()
                        .any(|r| live || r.vfo == self.active + 1)
                    && !self.scanning_range
                    && (!live
                        || (s.extra.iq_vfo.is_none()
                            && s.extra.decoder == crate::decoder::Kind::Off))
                    && ui
                        .button("−")
                        .on_hover_text("Remove selected receiver")
                        .clicked()
                {
                    if t.vfos.len() == 1 {
                        t.vfos[0].disabled = true;
                        t.vfos[0].offset = 0;
                        s.recording.vfo = None;
                    } else {
                        t.vfos.remove(self.active);
                        forget_panel(
                            &mut self.prefs.instance_order,
                            &mut self.prefs.instance_open,
                            &mut self.layout_epoch,
                            "radio",
                            self.active,
                        );
                        if s.extra.rig_vfo > self.active {
                            s.extra.rig_vfo = if s.extra.rig_vfo == self.active + 1 {
                                0
                            } else {
                                s.extra.rig_vfo - 1
                            };
                            if let Some(rx) = &self.session {
                                let _ = rx.commands.send(Control::RigVfo(s.extra.rig_vfo));
                            }
                        }
                        for j in &mut s.extra.decoders {
                            if j.decoder_vfo > self.active + 1 {
                                j.decoder_vfo -= 1;
                            }
                        }
                        for j in &mut s.extra.recorders {
                            if let Some(v) = &mut j.options.vfo
                                && *v > self.active
                            {
                                *v -= 1;
                            }
                        }
                        self.prefs.colors.remove(self.active);
                        for r in &mut s.extra.streams {
                            if r.vfo > self.active + 1 {
                                r.vfo -= 1;
                            }
                        }
                        if let Some(i) = &mut s.extra.iq_vfo {
                            *i = i
                                .saturating_sub(usize::from(*i > self.active + 1))
                                .min(t.vfos.len());
                        }
                        let i = &mut s.extra.decoder_vfo;
                        *i = i
                            .saturating_sub(usize::from(*i > self.active + 1))
                            .min(t.vfos.len());
                        s.recording.vfo = s.recording.vfo.and_then(|i| {
                            if i == self.active {
                                None
                            } else {
                                Some(i - usize::from(i > self.active))
                            }
                        });
                        self.active = self.active.saturating_sub(1);
                    }
                }
            };
            if tight {
                ui.menu_button("More", |ui| {
                    ui.set_max_width(260.);
                    channel_buttons(ui);
                });
                ui.end_row();
            } else {
                channel_buttons(ui);
            }
            let [r, g, b] = self.prefs.colors[self.active];
            let c = ink(ui, Color32::from_rgb(r, g, b));
            let mut hz = t
                .center
                .saturating_add_signed(t.vfos[self.active].offset as i64);
            let dial = ui.add_enabled_ui(self.tools.field.unlocked(), |ui| {
                ui.style_mut().override_text_style = Some(egui::TextStyle::Heading);
                ui.visuals_mut().override_text_color = Some(c);
                let changed = if self.prefs.digit_tuning && !tight {
                    digit_control(ui, &mut hz)
                } else {
                    ui.add(
                        DragValue::new(&mut hz)
                            .speed(match t.vfos[self.active].snap_hz {
                                0 => self.prefs.step,
                                n => n as i32,
                            })
                            .custom_formatter(|v, _| {
                                let hz = v as u64;
                                format!(
                                    "{} {:03} {:03}",
                                    hz / 1000000,
                                    (hz / 1000) % 1000,
                                    hz % 1000
                                )
                            })
                            .custom_parser(|v| parse_dial(v).map(|n| n as f64))
                            .range(0..=100000000000u64)
                            .suffix(" Hz"),
                    )
                    .on_hover_text("Drag to tune or click to enter Hz")
                    .changed()
                };
                if changed {
                    if self.prefs.center_mode
                        && (!live || s.extra.rig_if != 0 || tunable(s.source.kind))
                    {
                        t.center = hz;
                        t.vfos[self.active].offset = 0;
                    } else {
                        select_frequency(
                            t,
                            self.active,
                            hz,
                            self.rate,
                            !live || s.extra.rig_if != 0 || tunable(s.source.kind),
                        );
                    }
                }
            });
            #[cfg(test)]
            self.transport_test.push(dial.response.rect);
            let _ = dial;
            let v = &mut t.vfos[self.active];
            if idle {
                return;
            }
            if !tight {
                ui.toggle_value(&mut v.muted, "Mute");
            }
            ui.add_sized(
                [80., 18.],
                Slider::new(&mut v.volume, 0.0..=1.).show_value(false),
            )
            .on_hover_text("Selected channel volume");
            let scanning = self.scan.is_some() || self.scanning_range || self.tools.watching();
            ui.add_enabled_ui(!scanning, |ui| {
                ui.toggle_value(
                    &mut self.tools.field.locked,
                    if tight { "Lock" } else { "Lock tuning" },
                )
                .on_hover_text("Prevent tuning from the dial, waterfall and bookmarks.");
            })
            .response
            .on_disabled_hover_text("Stop scanning or priority checks to lock tuning.");
            ui.add_enabled_ui(self.tools.field.unlocked(), |ui| {
                ui.checkbox(&mut self.prefs.peak_snap, "Snap to peak");
                ui.toggle_value(&mut self.prefs.center_mode, "Center")
                    .on_hover_text("Center the selected station");
            });
            if tight {
                return;
            }
            if live
                && !v.disabled
                && v.in_capture(self.rate)
                && let Some(snr) = self.scope.snr.get(self.active)
            {
                ui.add(
                    egui::ProgressBar::new((snr / 60.).clamp(0., 1.))
                        .desired_width(104.)
                        .text(format!("SNR {snr:.1} dB")),
                );
            }
            let db = self.levels.get(self.active).copied().unwrap_or(-140.);
            ui.monospace(format!("{db:.1} dBFS"));
            if !compact {
                ui.add(
                    egui::ProgressBar::new(((db + 110.) / 110.).clamp(0., 1.))
                        .desired_width(95.)
                        .desired_height(6.)
                        .fill(c),
                );
            }
        });
        if !tight {
            self.mode_bar(ui);
        }
        ui.add_space(5.);
    }
    fn demodulation(ui: &mut Ui, v: &mut Vfo) {
        ui.checkbox(&mut v.auxiliary, "Exclude from mixed audio");
        for mode in Mode::ALL {
            if ui
                .selectable_label(v.mode == mode, format!("{mode:?}"))
                .clicked()
            {
                v.set_mode(mode);
            }
        }
    }
    fn mode_bar(&mut self, ui: &mut Ui) {
        if self.prefs.settings.tuning.vfos[self.active].disabled {
            ui.small("Receiver disabled. Use + to restore the last receiver.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let v = &mut self.prefs.settings.tuning.vfos[self.active];
            Self::demodulation(ui, v);
            ui.separator();
            if v.snap_hz == 0 {
                ui.label("Step");
                ui.add(
                    DragValue::new(&mut self.prefs.step)
                        .range(1..=1000000)
                        .suffix(" Hz"),
                );
                if ui
                    .small_button("Override")
                    .on_hover_text("Set a separate step for this receiver")
                    .clicked()
                {
                    v.snap_hz = self.prefs.step.max(1) as u32;
                }
            } else {
                ui.label("VFO step");
                ui.add(
                    DragValue::new(&mut v.snap_hz)
                        .range(1..=1000000)
                        .suffix(" Hz"),
                );
                if ui
                    .small_button("Inherit")
                    .on_hover_text("Use the shared tuning step")
                    .clicked()
                {
                    v.snap_hz = 0;
                }
            }
            ui.label("Zoom");
            ui.add(
                Slider::new(
                    &mut self.prefs.zoom,
                    1.0..=super::scope::max_zoom(self.rate),
                )
                .logarithmic(true)
                .suffix("×"),
            );
            if ui.button("Fit").clicked() {
                self.prefs.zoom = 1.;
            }
            let p = &mut self.prefs;
            let mut top = p.floor + p.range;
            ui.add(
                DragValue::new(&mut p.floor)
                    .prefix("Min ")
                    .suffix(" dB")
                    .range(-160.0..=top - 10.),
            );
            ui.add(
                DragValue::new(&mut top)
                    .prefix("Max ")
                    .suffix(" dB")
                    .range((p.floor + 10.)..=0.),
            );
            p.range = top - p.floor;
        });
    }
    fn instance_panel(&mut self, ui: &mut Ui, key: &str) {
        if let Some(i) = key.strip_prefix("decoder").and_then(|n| n.parse().ok()) {
            self.decoder_controls(ui, Some(i));
            return;
        }
        if let Some(uid) = key.strip_prefix("plugin").and_then(|n| n.parse().ok()) {
            self.prefs.instances.panel(ui, uid);
            if let Some((slot, name)) = self.prefs.instances.live_slot(uid) {
                self.plugin_controls(ui, Some((slot, name)));
            }
            return;
        }
        if let Some(i) = key
            .strip_prefix("radio")
            .and_then(|v| v.parse::<usize>().ok())
        {
            let s = &mut self.prefs.settings;
            let v = &mut s.tuning.vfos[i];
            field(ui, "Name", &mut v.name);
            ui.horizontal(|ui| {
                let mut enabled = !v.disabled;
                if ui.checkbox(&mut enabled, "Enabled").changed() {
                    v.disabled = !enabled;
                }
                ui.selectable_value(&mut self.active, i, "Select");
                ui.checkbox(&mut v.muted, "Mute");
            });
            ui.add(
                Slider::new(&mut v.volume, 0.0..=1.)
                    .clamping(egui::SliderClamping::Edits)
                    .text("Volume"),
            );
            ui.label(format!(
                "{:?}   {} Hz",
                v.mode,
                s.tuning.center.saturating_add_signed(v.offset as i64)
            ));
            ui.push_id(key, |ui| {
                ui.collapsing("Channel settings", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        Self::demodulation(ui, &mut self.prefs.settings.tuning.vfos[i]);
                    });
                    self.channel_controls(ui, i);
                });
            });
        } else if let Some(i) = key
            .strip_prefix("recorder")
            .and_then(|v| v.parse::<usize>().ok())
        {
            if i == 0 {
                field(ui, "Name", &mut self.prefs.settings.extra.recorder_name);
                self.record_buttons(ui);
            } else {
                let s = &mut self.prefs.settings;
                let job = &mut s.extra.recorders[i - 1];
                field(ui, "Name", &mut job.name);
                ui.checkbox(&mut job.enabled, "Start with receiver");
                if let Some(session) = &self.session
                    && let Some(m) = self.meters.get(i)
                {
                    if i == s.extra.rig_recorder
                        && s.extra.rig_meteor.is_none()
                        && !s.rigctl.is_empty()
                        && !s.extra.rig_record_dir.is_empty()
                    {
                        ui.label("Controlled by rigctl");
                    } else if ui
                        .button(if m.recording { "Stop" } else { "Record" })
                        .clicked()
                    {
                        let _ = session
                            .commands
                            .send(Control::Recorder(i, (!m.recording).then(|| job.clone())));
                    }
                }
            }
        }
    }
    fn instances_layout(&mut self) -> Vec<(String, String)> {
        let p = &mut self.prefs;
        let s = &p.settings;
        let mut entries: Vec<_> = s
            .tuning
            .vfos
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("radio{i}"), v.label(i)))
            .collect();
        entries.push((
            "recorder0".to_string(),
            format!("Recorder {}", s.extra.recorder_name),
        ));
        for (i, r) in s.extra.recorders.iter().enumerate() {
            entries.push((
                format!("recorder{}", i + 1),
                format!("Recorder {} {}", i + 1, r.name),
            ));
        }
        entries.push((
            "decoder0".into(),
            format!("Decoder {}", s.extra.decoder_name),
        ));
        for (i, d) in s.extra.decoders.iter().enumerate() {
            entries.push((
                format!("decoder{}", i + 1),
                format!("Decoder {} {}", i + 1, d.name),
            ));
        }
        if !cfg!(target_os = "android") {
            entries.extend(p.instances.headings());
        }
        entries
    }
    // Use one sequence for the entire sidebar. Older preferences contain
    // only instance keys, with the group inserted after the first heading.
    fn panel_sequence(&mut self, instances: &[(String, String)]) -> Vec<usize> {
        let p = &mut self.prefs;
        if !p.separate_panels {
            return p.order.clone();
        }
        let keys: std::collections::HashMap<_, _> = instances
            .iter()
            .enumerate()
            .map(|(i, (k, _))| (k.clone(), i + LABELS.len()))
            .chain((0..LABELS.len()).map(|i| (format!("panel{i}"), i)))
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut ids: Vec<_> = p
            .instance_order
            .iter()
            .filter_map(|key| keys.get(key).copied())
            .filter(|id| seen.insert(*id))
            .collect();
        if !ids.iter().any(|id| *id < LABELS.len()) {
            ids.insert(0, p.order[0]);
            seen.insert(p.order[0]);
            ids.extend((LABELS.len()..keys.len()).filter(|id| seen.insert(*id)));
        }
        ids.extend(
            p.order
                .iter()
                .copied()
                .chain(LABELS.len()..keys.len())
                .filter(|id| seen.insert(*id)),
        );
        p.instance_open.retain(|k, _| keys.contains_key(k));
        self.save_panel_order(&ids, instances);
        ids
    }
    fn save_panel_order(&mut self, panels: &[usize], instances: &[(String, String)]) {
        let p = &mut self.prefs;
        p.order = panels
            .iter()
            .copied()
            .filter(|&i| i < LABELS.len())
            .collect();
        if p.separate_panels {
            p.instance_order = panels
                .iter()
                .map(|&i| {
                    if i < LABELS.len() {
                        format!("panel{i}")
                    } else {
                        instances[i - LABELS.len()].0.clone()
                    }
                })
                .collect();
        } else {
            let mut main = p.order.iter();
            for k in &mut p.instance_order {
                if k.starts_with("panel")
                    && let Some(id) = main.next()
                {
                    *k = format!("panel{id}");
                }
            }
        }
    }
    pub fn controls(&mut self, ui: &mut Ui) {
        ui.add_space(5.);
        #[cfg(target_os = "macos")]
        ui.hyperlink_to(
            "Privacy policy",
            "https://github.com/JuanARoig/sdr-rs/blob/main/ipad/PRIVACY.md",
        );
        if ui.ctx().screen_rect().height() < 350. || ui.ctx().screen_rect().width() < 450. {
            ui.collapsing("Mode, step and zoom", |ui| self.mode_bar(ui));
        }
        let epoch = self.layout_epoch;
        let mut reorder = None;
        if self.prefs.lock_menu {
            self.dragging_panel = None;
        }
        let instances = if self.prefs.separate_panels {
            self.instances_layout()
        } else {
            vec![]
        };
        let mut panels = self.panel_sequence(&instances);
        for id in panels.iter().copied() {
            let extra = id.checked_sub(LABELS.len()).and_then(|i| instances.get(i));
            let (title, key, open) = if let Some((key, name)) = extra {
                (
                    name.as_str(),
                    key.clone(),
                    self.prefs.instance_open.get(key).copied().unwrap_or(false),
                )
            } else {
                (LABELS[id], format!("panel{id}"), self.prefs.open[id])
            };
            let result = CollapsingHeader::new(RichText::new(title).strong().size(15.))
                .id_salt(("panel", self.layout_epoch, &key))
                .default_open(open)
                .show(ui, |ui| match id {
                    0 => self.source_controls(ui),
                    1 => self.channel_controls(ui, self.active),
                    2 => self.record_controls(ui),
                    3 => self.range_controls(ui),
                    4 => self.bookmarks(ui),
                    5 => self.display_controls(ui),
                    6 => self.network_controls(ui),
                    7 => self.decoder_controls(ui, None),
                    8 => self.setup_controls(ui),
                    _ => self.instance_panel(ui, &key),
                });
            if epoch != self.layout_epoch {
                break;
            }
            let title = &result.header_response;
            #[cfg(test)]
            self.headings.insert(id, title.rect);
            if !self.prefs.lock_menu {
                let (origin, cursor, drag, released) = ui.input(|i| {
                    (
                        i.pointer.press_origin(),
                        i.pointer.latest_pos(),
                        i.pointer.is_decidedly_dragging(),
                        i.pointer.primary_released(),
                    )
                });
                if drag
                    && self.dragging_panel.is_none()
                    && origin.is_some_and(|pos| title.rect.contains(pos))
                {
                    self.dragging_panel = Some(id);
                }
                if let (Some(source), Some(pos)) = (self.dragging_panel, cursor) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if title.rect.expand(3.).contains(pos) {
                        let below = pos.y > title.rect.center().y;
                        let y = if below {
                            title.rect.bottom()
                        } else {
                            title.rect.top()
                        };
                        ui.painter().hline(title.rect.x_range(), y, (2., MINT));
                        if released && source != id {
                            reorder = Some((source, id, below));
                        }
                    }
                }
            }
            let open = result.fully_open() || (!result.fully_closed() && open);
            if extra.is_some() {
                self.prefs.instance_open.insert(key, open);
            } else {
                self.prefs.open[id] = open;
            }
            ui.separator();
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.dragging_panel = None;
        }
        if let Some((from, to, after)) = reorder
            && epoch == self.layout_epoch
        {
            move_panel(&mut panels, from, to, after);
            self.save_panel_order(&panels, &instances);
            self.store();
        }
        if ui.button("Save settings").clicked() {
            self.note = "Settings saved".into();
            self.store();
        }
        ui.add_space(14.);
    }
    fn auxiliary(
        ui: &mut Ui,
        t: &mut crate::engine::Tuning,
        colors: &mut Vec<[u8; 3]>,
        index: &mut usize,
    ) {
        if ui.button("New independent VFO").clicked() {
            let off = t.vfos.get(index.saturating_sub(1)).map_or(0, |v| v.offset);
            *index = t.auxiliary(off);
            sync_colors(colors, t.vfos.len());
        }
        if let Some(v) = index.checked_sub(1).and_then(|i| t.vfos.get_mut(i))
            && v.auxiliary
        {
            ui.add(
                DragValue::new(&mut v.offset)
                    .prefix("Offset ")
                    .suffix(" Hz"),
            );
        }
    }
    fn network_controls(&mut self, ui: &mut Ui) {
        let current = crate::stream::Primary::from_settings(&self.prefs.settings);
        let mut draft = self.primary_draft.take().unwrap_or_else(|| current.clone());
        ui.add_enabled_ui(!self.primary_pending && !self.stopping, |ui| {
            let s = &mut draft;
            field(ui, "Audio destination · UDP", &mut s.udp_audio);
            field(ui, "I/Q destination · UDP", &mut s.udp_iq);
            use crate::stream::Sample;
            for (name, val) in [
                ("UDP audio", &mut s.udp_audio_format),
                ("UDP I/Q", &mut s.udp_iq_format),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(name);
                    for kind in [Sample::I8, Sample::I16, Sample::I32, Sample::F32] {
                        ui.selectable_value(val, kind, format!("{kind:?}"));
                    }
                });
            }
            ui.checkbox(&mut s.udp_mono, "Mono UDP audio");
            ui.add(
                DragValue::new(&mut s.udp_packet)
                    .range(8..=65507)
                    .suffix(" bytes max per packet"),
            );
            ui.add(
                DragValue::new(&mut s.network_rate)
                    .range(8000..=192000)
                    .suffix(" Hz network audio"),
            );
            for (label, cfg, audio) in [
                ("Audio · TCP", &mut s.tcp_audio, true),
                ("I/Q · TCP", &mut s.tcp_iq, false),
            ] {
                ui.push_id(label, |ui| {
                    field(ui, label, &mut cfg.address);
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut cfg.connect, false, "Listen");
                        ui.selectable_value(&mut cfg.connect, true, "Connect");
                        if audio {
                            ui.checkbox(&mut cfg.mono, "Mono");
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for kind in [Sample::I8, Sample::I16, Sample::I32, Sample::F32] {
                            ui.selectable_value(&mut cfg.sample, kind, format!("{kind:?}"));
                        }
                    });
                });
            }
        });
        if let Some(session) = &self.session {
            if draft != current {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.primary_pending && !self.stopping,
                            Button::new("Apply destinations"),
                        )
                        .clicked()
                    {
                        self.primary_pending = session
                            .commands
                            .send(Control::Primary(Box::new(draft.clone())))
                            .is_ok();
                    }
                    if ui
                        .add_enabled(!self.primary_pending, Button::new("Cancel"))
                        .clicked()
                    {
                        draft = current;
                    }
                });
            }
            self.primary_draft = Some(draft);
        } else {
            draft.save(&mut self.prefs.settings);
        }
        let live = self.session.is_some();
        ui.add_enabled_ui(
            !self.waiting_usb() && (!live || (self.samples > 0 && !self.stopping)),
            |ui| {
                use crate::stream::Sample;
                let s = &mut self.prefs.settings;
                let x = &mut s.extra;
                ui.separator();
                if ui.button("Add network stream").clicked() {
                    let new_route = crate::stream::Route {
                        paused: live,
                        vfo: self.active + 1,
                        ..Default::default()
                    };
                    if live {
                        self.stream_drafts.push(new_route.clone());
                    }
                    x.streams.push(new_route);
                }
                let mut remove = None;
                let routes = if live {
                    &mut self.stream_drafts
                } else {
                    &mut x.streams
                };
                for (i, r) in routes.iter_mut().enumerate() {
                    ui.push_id(("stream", i), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if live {
                                self.stream_status.get(&i).copied().unwrap_or("Idle")
                            } else {
                                "Idle"
                            });
                            let mut custom = r.packet != 0;
                            if ui.checkbox(&mut custom, "Packet size").changed() {
                                r.packet = if custom { x.udp_packet } else { 0 };
                            }
                            if custom {
                                ui.add(
                                    DragValue::new(&mut r.packet)
                                        .range(8..=65507)
                                        .suffix(" bytes"),
                                );
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            if r.vfo != 0 {
                                ui.add(
                                    DragValue::new(&mut r.vfo)
                                        .range(1..=s.tuning.vfos.len())
                                        .prefix("VFO "),
                                );
                            }
                            if ui.selectable_label(!r.iq, "Audio").clicked() {
                                r.iq = false;
                                r.vfo = r.vfo.max(1);
                                r.rate = r.rate.clamp(8000, 192000);
                            }
                            if ui.selectable_label(r.iq && r.vfo != 0, "VFO I/Q").clicked() {
                                r.iq = true;
                                r.output.mono = false;
                                r.vfo = r.vfo.max(1);
                            }
                            if ui.selectable_label(r.vfo == 0, "Full-band I/Q").clicked() {
                                r.iq = true;
                                r.output.mono = false;
                                r.vfo = 0;
                            }
                            if !live && ui.button("Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                        if r.iq && r.vfo != 0 && !live {
                            Self::auxiliary(ui, &mut s.tuning, &mut self.prefs.colors, &mut r.vfo);
                        }
                        field(ui, "Host:port (empty disables)", &mut r.output.address);
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(&mut r.udp, true, "UDP");
                            ui.selectable_value(&mut r.udp, false, "TCP");
                            if !r.udp {
                                ui.checkbox(&mut r.output.connect, "Connect as client");
                            }
                            if !r.iq {
                                ui.checkbox(&mut r.output.mono, "Mono");
                            }
                            if r.vfo == 0 {
                                ui.label(format!("{} S/s", self.rate));
                            } else {
                                ui.add(
                                    DragValue::new(&mut r.rate)
                                        .range(
                                            8000..=if r.iq {
                                                crate::source::MAX_IQ_RATE
                                            } else {
                                                192000
                                            },
                                        )
                                        .suffix(" Hz"),
                                );
                            }
                            for kind in [Sample::I8, Sample::I16, Sample::I32, Sample::F32] {
                                ui.selectable_value(
                                    &mut r.output.sample,
                                    kind,
                                    format!("{kind:?}"),
                                );
                            }
                        });
                        if let Some(session) = &self.session {
                            let active = self.live_streams.contains(&i);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        !r.output.address.trim().is_empty(),
                                        Button::new(if active { "Apply" } else { "Start stream" }),
                                    )
                                    .clicked()
                                {
                                    r.paused = false;
                                    let _ =
                                        session.commands.send(Control::Stream(i, Some(r.clone())));
                                }
                                if ui.button("Stop stream").clicked() {
                                    r.paused = true;
                                    let _ = session.commands.send(Control::Stream(i, None));
                                }
                            });
                        } else {
                            let mut enabled = !r.paused;
                            if ui.checkbox(&mut enabled, "Start with receiver").changed() {
                                r.paused = !enabled;
                            }
                        }
                        ui.separator();
                    });
                }
                if let Some(i) = remove {
                    x.streams.remove(i);
                }
            },
        );
        ui.add_enabled_ui(!live, |ui| {
            let s = &mut self.prefs.settings;
            let x = &mut s.extra;
            let mut single = x.iq_vfo.is_some();
            if ui.checkbox(&mut single, "Export one VFO").changed() {
                x.iq_vfo = single.then_some(self.active + 1);
            }
            if let Some(v) = &mut x.iq_vfo {
                ui.add(
                    DragValue::new(v)
                        .range(1..=s.tuning.vfos.len())
                        .prefix("VFO "),
                );
                Self::auxiliary(ui, &mut s.tuning, &mut self.prefs.colors, v);
                ui.add(
                    DragValue::new(&mut x.iq_rate)
                        .range(8000..=crate::source::MAX_IQ_RATE)
                        .suffix(" S/s"),
                );
            }
            let mut auto = !x.rig_client_manual;
            if ui
                .checkbox(&mut auto, "Connect rig client on Start")
                .changed()
            {
                x.rig_client_manual = !auto;
            }
            let mut auto = !x.rig_server_manual;
            if ui
                .checkbox(&mut auto, "Start rig server on Start")
                .changed()
            {
                x.rig_server_manual = !auto;
            }
            field(ui, "Follow rigctld", &mut x.rig_client);
            ui.add(
                DragValue::new(&mut x.rig_if)
                    .prefix("Fixed IF ")
                    .suffix(" Hz"),
            );
            field(
                ui,
                "Remote recording folder (optional)",
                &mut x.rig_record_dir,
            );
            let mut meteor = vec![];
            if x.decoder == crate::decoder::Kind::Meteor {
                meteor.push((0, &x.decoder_name));
            }
            for (idx, job) in x.decoders.iter().enumerate() {
                if job.enabled && job.decoder == crate::decoder::Kind::Meteor {
                    meteor.push((idx + 1, &job.name));
                }
            }
            if !meteor.is_empty() || x.rig_meteor.is_some() {
                ComboBox::from_label("Satellite pass recording")
                    .selected_text(
                        x.rig_meteor
                            .map_or_else(|| "WAV".into(), |id| format!("Meteor {id}")),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut x.rig_meteor, None, "WAV");
                        for (id, name) in meteor {
                            ui.selectable_value(
                                &mut x.rig_meteor,
                                Some(id),
                                format!("Meteor {id} {name}"),
                            );
                        }
                    });
            }
            if x.rig_meteor.is_none() {
                let label = |i: usize| {
                    if i == 0 {
                        format!("Main {}", x.recorder_name)
                    } else {
                        format!(
                            "Recorder {i} {}",
                            x.recorders.get(i - 1).map_or("", |job| job.name.as_str())
                        )
                    }
                };
                ComboBox::from_label("Rigctl recorder")
                    .selected_text(label(x.rig_recorder))
                    .show_ui(ui, |ui| {
                        for i in 0..=x.recorders.len() {
                            ui.selectable_value(&mut x.rig_recorder, i, label(i));
                        }
                    });
            } else {
                ui.small("AOS starts a new symbol file. LOS stops recording.");
            }
            field(ui, "Rigctl bind address", &mut s.rigctl);
            if self.idle_rig.is_some() {
                if ui.button("Stop idle listener").clicked(){self.idle_rig=None;}
            } else if !s.rigctl.is_empty() && ui.button("Listen while stopped").on_hover_text("Allow a rig client to start this receiver. Use a loopback address for local clients.").clicked() {
                match crate::rig::Rig::bind(&s.rigctl){
                    Ok(Some(mut r))=>{ r.permissions(x);self.idle_rig=Some((s.rigctl.clone(),r)); },
                    Ok(None)=>(),
                    Err(e)=>self.note=format!("Cannot listen for rig commands ({e})"),
                }
            }
            ui.collapsing("Rigctl permissions", |ui| {
                ui.checkbox(&mut x.rig_lock_frequency, "Lock VFO frequency");
                ui.checkbox(&mut x.rig_lock_center, "Lock center frequency");
                ui.checkbox(&mut x.rig_lock_mode, "Lock mode and step");
                ui.checkbox(&mut x.rig_lock_power, "Lock start and stop");
            });
            ui.small("Use host:port. Leave empty to disable.");
        });
        let s = &mut self.prefs.settings;
        let id = &mut s.extra.rig_vfo;
        let prev = *id;
        *id = (*id).min(s.tuning.vfos.len());
        let label = |i: usize| {
            if i == 0 {
                "Server VFO 1, client center".into()
            } else {
                s.tuning.vfos[i - 1].label(i - 1)
            }
        };
        ComboBox::from_label("Rig target")
            .selected_text(label(*id))
            .show_ui(ui, |ui| {
                for i in 0..=s.tuning.vfos.len() {
                    ui.selectable_value(id, i, label(i));
                }
            });
        if let Some(rx) = &self.session {
            if *id != prev {
                let _ = rx.commands.send(Control::RigVfo(*id));
            }
            if !s.rigctl.is_empty()
                && ui
                    .button(if self.rigs.0 {
                        "Stop rig server"
                    } else {
                        "Start rig server"
                    })
                    .clicked()
            {
                let _ = rx.commands.send(Control::RigServer(!self.rigs.0));
            }
            if !s.extra.rig_client.is_empty()
                && ui
                    .button(if self.rigs.1 {
                        "Disconnect rig client"
                    } else {
                        "Connect rig client"
                    })
                    .clicked()
            {
                let _ = rx.commands.send(Control::RigClient(!self.rigs.1));
            }
        }
    }
    fn source_controls(&mut self, ui: &mut Ui) {
        self.reconnect_ui(ui);
        self.calibration_ui(ui);
        let live = self.session.is_some() || self.waiting_usb();
        let s = &mut self.prefs.settings;
        let src = &mut s.source;
        let previous = src.clone();
        let old_key = devices::key(src, &self.devices);
        ui.add_enabled_ui(!live, |ui| {
            let prev = src.kind;
            ComboBox::from_id_salt("source")
                .width(ui.available_width())
                .selected_text(format!("{:?}", prev))
                .show_ui(ui, |ui| {
                    for (kind, label) in [
                        (Input::Demo, "Demo · four signals"),
                        (Input::Wav, "WAV · stereo I/Q"),
                        (Input::Raw, "Raw I/Q file"),
                        #[cfg(all(
                            feature = "rtl",
                            any(
                                target_os = "linux",
                                target_os = "macos",
                                target_os = "windows",
                                target_os = "android"
                            )
                        ))]
                        (Input::Rtl, "RTL-SDR · USB"),
                        #[cfg(any(
                            feature = "soapy",
                            not(any(target_os = "android", target_os = "ios"))
                        ))]
                        (Input::Soapy, "SoapySDR"),
                        #[cfg(all(feature = "audio", not(target_os = "android")))]
                        (Input::Soundcard, "Soundcard · stereo I/Q"),
                        (Input::Native, "Native SDR drivers"),
                        (Input::RtlTcp, "RTL-TCP"),
                        (Input::Sdrpp, "SDR++ server"),
                        (Input::Spyserver, "SpyServer"),
                        (Input::Tcp, "Raw TCP"),
                        (Input::Udp, "Raw UDP"),
                    ] {
                        ui.selectable_value(&mut src.kind, kind, label);
                    }
                });
            if src.kind != prev {
                src.bias_tee = false;
                self.confirm_bias = false;
                src.gain = None;
                src.device = 0;
                src.hardware = Default::default();
                src.remote_setup = false;
                src.address = match src.kind {
                    Input::Native => {
                        src.rate = 2500000;
                        "airspy"
                    }
                    Input::RtlTcp => "127.0.0.1:1234",
                    Input::Sdrpp => "127.0.0.1:5259",
                    Input::Spyserver => "127.0.0.1:5555",
                    Input::Tcp | Input::Udp => "127.0.0.1:7355",
                    _ => "",
                }
                .into();
                if src.kind == Input::Soundcard {
                    src.rate = 48000;
                }
                if matches!(src.kind, Input::Rtl | Input::RtlTcp | Input::Demo) && src.rate < 900001
                {
                    src.rate = 1024000;
                }
                s.audio = cfg!(feature = "audio") && src.kind != Input::Demo;
            }
            match src.kind {
                Input::Demo => {
                    ui.small("NFM at center · AM −60 kHz · CW +85 kHz · WFM +245 kHz");
                }
                Input::Wav | Input::Raw => {
                    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
                    if src.kind == Input::Wav
                        && ui.button("Choose I/Q WAV in Files").clicked()
                        && let Err(e) = self.usb.documents(91)
                    {
                        self.note = e.to_string();
                    }
                    ui.label("WAV, raw or SigMF file");
                    let changed = ui.text_edit_singleline(&mut src.address).changed()
                        | picker::browse(ui, &mut src.address, false);
                    if ui.button("Read SigMF metadata").clicked() {
                        let filename = src.address.clone();
                        match crate::archive::load(std::path::Path::new(&filename), src) {
                            Ok(hz) => {
                                s.tuning.center = hz;
                                self.note = format!("SigMF at {hz} Hz");
                            }
                            Err(e) => self.note = e.to_string(),
                        }
                    }
                    let detect = ui
                        .checkbox(
                            &mut self.prefs.detect_center,
                            "Read frequency from filename",
                        )
                        .changed();
                    if (changed || detect)
                        && self.prefs.detect_center
                        && let Some(hz) = crate::source::recording_center(&src.address)
                    {
                        s.tuning.center = hz;
                    }
                    ui.checkbox(&mut src.repeat, "Loop playback");
                }
                Input::Rtl => {
                    #[cfg(target_os = "android")]
                    ui.small("Connect the RTL-SDR over USB. Press Start and allow access.");
                    if !live {
                        ui.ctx().request_repaint_after(Duration::from_secs(4));
                    }
                    let refresh = ui.small_button("Refresh USB devices").clicked();
                    if !live
                        && (refresh
                            || self
                                .device_refresh
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(4)))
                    {
                        self.device_refresh = Some(Instant::now());
                        #[cfg(all(target_os = "android", feature = "rtl"))]
                        let names = self.usb.devices(0);
                        #[cfg(not(all(target_os = "android", feature = "rtl")))]
                        let names = crate::source::devices();
                        match names {
                            Ok(list) => self.devices = list,
                            Err(e) => self.note = e.to_string(),
                        }
                    }
                    if self.devices.is_empty() {
                        ui.small("No receiver listed yet");
                        ui.add(DragValue::new(&mut src.device).prefix("Device "));
                    } else {
                        ComboBox::from_id_salt("usb-list")
                            .width(ui.available_width())
                            .selected_text(
                                self.devices
                                    .get(src.device)
                                    .map_or("Select receiver", String::as_str),
                            )
                            .show_ui(ui, |ui| {
                                for (i, name) in self.devices.iter().enumerate() {
                                    ui.selectable_value(&mut src.device, i, name);
                                }
                            });
                    }
                }
                Input::Native => {
                    ComboBox::from_label("Driver")
                        .selected_text(&src.address)
                        .show_ui(ui, |ui| {
                            for &(key, label, rate) in crate::native::DRIVERS {
                                if cfg!(target_os = "android")
                                    && crate::native::family(key).is_none()
                                    && !matches!(
                                        key,
                                        "hermes" | "spectran" | "rfspace" | "pluto-ip"
                                    )
                                {
                                    continue;
                                }
                                if ui.selectable_label(src.address == key, label).clicked()
                                    && src.address != key
                                {
                                    src.hardware = Default::default();
                                    src.device = 0;
                                    src.bias_tee = false;
                                    self.confirm_bias = false;
                                    src.gain = None;
                                    src.address = key.into();
                                    src.rate = rate;
                                    src.remote_setup = crate::native::hosted(key);
                                }
                            }
                        });
                    if crate::native::hosted(&src.address) {
                        ui.small("Choose the module’s device and rate after Start.");
                    } else {
                        #[cfg(all(target_os = "android", feature = "rtl"))]
                        if let Some(family) = crate::native::family(&src.address) {
                            match self.usb.devices(family) {
                                Ok(devices) => {
                                    if devices.is_empty() {
                                        ui.small("Connect the receiver by USB.");
                                    }
                                    for (index, name) in devices.iter().enumerate() {
                                        ui.selectable_value(&mut src.device, index, name);
                                    }
                                }
                                Err(e) => {
                                    ui.label(e.to_string());
                                }
                            }
                        }
                        self.discover.show(ui, src);
                        hardware_controls(ui, src);
                    }
                }
                #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
                Input::Soapy => self.soapy.show(ui, src),
                #[cfg(not(any(
                    feature = "soapy",
                    not(any(target_os = "android", target_os = "ios"))
                )))]
                Input::Soapy => field(ui, "Device arguments", &mut src.address),
                Input::Soundcard => {
                    #[cfg(all(feature = "audio", not(target_os = "android")))]
                    {
                        if self.inputs.is_none() || ui.button("Refresh stereo inputs").clicked() {
                            match crate::audio::input_names() {
                                Ok(names) => {
                                    self.inputs = Some((names, String::from("\0"), vec![]))
                                }
                                Err(e) => {
                                    self.note = e.to_string();
                                    self.inputs = Some(Default::default());
                                }
                            }
                        }
                        if let Some((names, key, rates)) = &mut self.inputs {
                            ComboBox::from_label("Input")
                                .selected_text(if src.address.is_empty() {
                                    "System default"
                                } else {
                                    src.address.as_str()
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut src.address,
                                        String::new(),
                                        "System default",
                                    );
                                    for name in names {
                                        ui.selectable_value(
                                            &mut src.address,
                                            name.clone(),
                                            name.as_str(),
                                        );
                                    }
                                });
                            if *key != src.address {
                                *key = src.address.clone();
                                *rates = crate::audio::input_rates(key).unwrap_or_else(|e| {
                                    self.note = e.to_string();
                                    vec![]
                                });
                            }
                            if !rates.is_empty() {
                                ComboBox::from_label("Stereo rate")
                                    .selected_text(format!("{} Hz", src.rate))
                                    .show_ui(ui, |ui| {
                                        for &rate in rates.iter() {
                                            ui.selectable_value(
                                                &mut src.rate,
                                                rate,
                                                format!("{rate} Hz"),
                                            );
                                        }
                                    });
                            }
                        }
                    }
                }
                _ => field(
                    ui,
                    if src.kind == Input::Udp {
                        "UDP bind address"
                    } else {
                        "Server address"
                    },
                    &mut src.address,
                ),
            }
            if !live
                && self
                    .prefs
                    .receivers
                    .select(&previous, old_key, src, &self.devices)
            {
                self.confirm_bias = false;
                self.note = "Restored receiver settings".into();
            }
            if matches!(src.kind, Input::Tcp | Input::Udp | Input::Raw) {
                ui.horizontal(|ui| {
                    for fmt in [
                        Format::Cu8,
                        Format::Cs8,
                        Format::Cs16,
                        Format::Cs32,
                        Format::Cf32,
                    ] {
                        ui.selectable_value(&mut src.format, fmt, format!("{fmt:?}"));
                    }
                });
            }
            if src.kind == Input::Sdrpp {
                ui.checkbox(&mut src.remote_setup, "Configure server before streaming");
            }
            if src.kind == Input::Spyserver {
                let h = &mut src.hardware;
                if !h.spy_profiles.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Saved settings apply to matching SpyServer devices.");
                        if ui.button("Forget saved settings").clicked() {
                            h.spy_profiles.clear();
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut h.spy_format, None, "Auto");
                    for fmt in [Format::Cu8, Format::Cs16, Format::Cf32] {
                        ui.selectable_value(&mut h.spy_format, Some(fmt), format!("{fmt:?}"));
                    }
                });
                if let Some((_, job)) = &self.spy_probe {
                    if job.is_finished() {
                        let (addr, job) = self.spy_probe.take().unwrap();
                        match job
                            .join()
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("Probe failed")))
                        {
                            Ok(info) => self.spy = Some((addr, info)),
                            Err(e) => self.note = e.to_string(),
                        }
                    } else {
                        ui.spinner();
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(100));
                    }
                } else if ui.button("Get server rates and gain range").clicked() {
                    let addr = src.address.clone();
                    self.spy_probe = Some((
                        addr.clone(),
                        std::thread::spawn(move || crate::spyserver::probe(&addr)),
                    ));
                }
                if let Some((_, (rates, max))) =
                    self.spy.as_ref().filter(|(addr, _)| addr == &src.address)
                {
                    ComboBox::from_label("Server rate")
                        .selected_text(format!("{} S/s", src.rate))
                        .show_ui(ui, |ui| {
                            for &(d, rate) in rates {
                                if ui
                                    .selectable_label(
                                        h.spy_decimation == Some(d),
                                        format!("{rate} S/s"),
                                    )
                                    .clicked()
                                {
                                    src.rate = rate;
                                    h.spy_decimation = Some(d);
                                }
                            }
                        });
                    ui.small(format!("Maximum gain index {max}"));
                }
                let mut manual = h.spy_decimation.is_some();
                if ui
                    .checkbox(&mut manual, "Set SpyServer decimation")
                    .changed()
                {
                    h.spy_decimation = manual.then_some(0);
                }
                if let Some(d) = &mut h.spy_decimation {
                    ui.add(DragValue::new(d).range(0..=31).prefix("2 ^ "));
                } else {
                    ui.small("Nearest supported sample rate is used.");
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Decimate");
                for n in [1, 2, 4, 8, 16, 32, 64] {
                    ui.selectable_value(&mut s.extra.decimate, n, format!("{n}×"));
                }
            });
            if !matches!(src.kind, Input::Wav | Input::Sdrpp)
                && !(src.kind == Input::Native
                    && (crate::native::hosted(&src.address)
                        || (src.address == "sdrplay" && src.hardware.if_mode != 0)))
            {
                ui.horizontal(|ui| {
                    ui.label("Rate");
                    rate_control(ui, &mut src.rate);
                });
            }
        });
        if src.kind == Input::Sdrpp {
            use crate::protocol::Pcm;
            let old = (src.remote_format, src.compression);
            ui.add_enabled_ui(!self.preparing, |ui| {
                ui.checkbox(&mut src.compression, "Zstandard compression");
                ui.horizontal(|ui| {
                    for f in [Pcm::I8, Pcm::I16, Pcm::F32] {
                        ui.selectable_value(&mut src.remote_format, f, format!("{f:?}"));
                    }
                });
            });
            if let Some(session) = &self.session {
                ui.label(format!("{:.2} Mbit/s", self.throughput));
                if old != (src.remote_format, src.compression) {
                    let _ = session
                        .commands
                        .send(Control::Transport(src.remote_format, src.compression));
                }
            }
        }
        if let Some(menu) = &mut self.menu
            && let Some(session) = &self.session
        {
            ui.separator();
            ui.strong("Remote source");
            for action in remote::show(ui, menu) {
                let _ = session.commands.send(Control::Action(action));
            }
            if self.preparing && ui.button("Begin streaming").clicked() {
                let _ = session.commands.send(Control::Begin);
            }
            ui.separator();
        }
        let before = src.clone();
        let native = src.kind == Input::Native;
        let ready = self.samples > 0 && !self.stopping;
        #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
        if live && src.kind == Input::Soapy {
            ui.add_enabled_ui(ready, |ui| self.soapy.adjust(ui, src, true));
        }
        if native {
            ui.add_enabled_ui(!live || ready, |ui| {
                let mut discovered_width = false;
                if matches!(
                    src.address.as_str(),
                    "usrp" | "bladerf" | "hackrf" | "plutosdr" | "airspy" | "airspyhf" | "hydrasdr"
                ) && src.hardware.uhd_slot.is_empty()
                {
                    let known = matches!(src.address.as_str(), "hackrf" | "plutosdr");
                    if (known
                        && !self
                            .device_menu
                            .as_ref()
                            .is_some_and(|(kind, _, _, _)| kind == &src.address))
                        || (!known && !live && ui.button("Read device controls").clicked())
                    {
                        match crate::remote::DeviceMenu::read(src) {
                            Ok(menu) => {
                                self.device_menu = Some((
                                    src.address.clone(),
                                    src.hardware.serial.clone(),
                                    src.hardware.channel,
                                    menu,
                                ))
                            }
                            Err(e) => {
                                self.device_menu = None;
                                self.note = e.to_string();
                            }
                        }
                    }
                    let h = &mut src.hardware;
                    if let Some((kind, serial, ch, menu)) = &self.device_menu
                        && kind == &src.address
                        && (known || (serial == &h.serial && *ch == h.channel))
                    {
                        for (title, target, values) in [
                            ("Device clock", &mut h.uhd_clock, &menu.clocks),
                            ("Device antenna", &mut h.rx_antenna, &menu.antennas),
                        ] {
                            if values.is_empty() {
                                continue;
                            }
                            ComboBox::from_label(title)
                                .selected_text(if target.is_empty() {
                                    "Current"
                                } else {
                                    target.as_str()
                                })
                                .show_ui(ui, |ui| {
                                    for v in values {
                                        ui.selectable_value(target, v.clone(), v);
                                    }
                                });
                        }
                        if !menu.widths.is_empty() {
                            discovered_width = true;
                            ComboBox::from_label("Device bandwidth")
                                .selected_text(
                                    h.rf_filter
                                        .map_or("Current".to_owned(), |v| format!("{v} Hz")),
                                )
                                .show_ui(ui, |ui| {
                                    for &hz in &menu.widths {
                                        ui.selectable_value(
                                            &mut h.rf_filter,
                                            Some(hz),
                                            format!("{hz} Hz"),
                                        );
                                    }
                                });
                        }
                        if !live && !menu.rates.is_empty() {
                            ComboBox::from_label("Device sample rate")
                                .selected_text(src.rate.to_string())
                                .show_ui(ui, |ui| {
                                    for &hz in &menu.rates {
                                        ui.selectable_value(&mut src.rate, hz, hz.to_string());
                                    }
                                });
                        }
                    }
                }
                if live && src.address == "spectran-rtsa" {
                    rtsa_controls(ui, &mut src.hardware, &mut src.gain);
                }
                for k in crate::native::panel::controls(src, self.rsp_model) {
                    if (discovered_width || src.address == "bladerf")
                        && k.name == "Live bandwidth (Hz)"
                    {
                        continue;
                    }
                    let mut n = k.value;
                    if k.toggle {
                        let mut yes = n != 0;
                        if ui.checkbox(&mut yes, k.name).changed() {
                            k.set(src, yes as i32);
                        }
                    } else if ui
                        .add(
                            Slider::new(&mut n, k.min..=k.max)
                                .step_by(k.step.into())
                                .text(k.name),
                        )
                        .changed()
                    {
                        k.set(src, n);
                    }
                }
            });
        }
        let rtl = matches!(src.kind, Input::Rtl | Input::RtlTcp);
        ui.add_enabled_ui(!live || ((rtl||native||matches!(src.kind,Input::Spyserver|Input::Soapy)) && ready), |ui| {
            if matches!(
                src.kind,
                Input::Rtl | Input::RtlTcp | Input::Soapy | Input::Spyserver
            ) {
                let stages=src.kind==Input::Soapy && !src.hardware.stages.is_empty();
                let mut auto = src.gain.is_none() && !(src.kind==Input::RtlTcp && src.hardware.rtl_gain_index.is_some());
                if ui
                    .checkbox(
                        &mut auto,
                        if src.kind == Input::Spyserver {
                            "Keep server gain"
                        } else if stages {
                            "Use only individual gains"
                        } else {
                            "Automatic tuner gain"
                        },
                    )
                    .changed()
                {
                    src.hardware.rtl_gain_index=None;
                    src.gain = if auto { None } else { Some(20.) };
                }
                if src.kind==Input::RtlTcp && let Some(index)=&mut src.hardware.rtl_gain_index {
                    ui.add(Slider::new(index,0..=28).text("Tuner gain index"));
                }
                if let Some(g) = &mut src.gain {
                    if src.kind == Input::Spyserver {
                        if let Some((_,(_,limit)))=self.spy.as_ref().filter(|(addr,_)|addr==&src.address){
                            *g=g.clamp(0.,*limit as f32);
                            ui.add_enabled(*limit>0,Slider::new(g,0.0..=*limit as f32).integer().text("Index"));
                        }else{ui.add(DragValue::new(g).range(0..=u32::MAX).prefix("Index ").max_decimals(0));}
                    } else {
                        if src.kind==Input::Rtl {
                            let steps=crate::source::GAIN_STEPS;
                            let mut index=crate::source::gain_index(*g);
                            ui.add(Slider::new(&mut index,0..=steps.len()-1).show_value(false));
                            *g=steps[index] as f32/10.;
                            ui.label(format!("R82xx gain  {:.1} dB",*g));
                        }else{ui.add(Slider::new(g, 0.0..=52.5).suffix(" dB"));}
                    }
                }
                if matches!(src.kind, Input::Rtl | Input::RtlTcp) {
                    ui.add(DragValue::new(&mut src.ppm).range(-488..=488).suffix(" ppm"));
                }
            }
            if rtl {
                ui.add_enabled_ui(!live, |ui| {ui.checkbox(&mut src.adaptive_buffer,"Adaptive playback buffer").on_hover_text("Gradually reduce the reserve after 10 seconds of stable USB playback.");});
                ui.checkbox(&mut src.digital_agc, "RTL digital AGC");
                ui.checkbox(&mut src.offset_tuning, "Offset tuning")
                    .on_hover_text("USB shifts the tuner LO and IF together by 125 kHz. Server support varies.");
                ComboBox::from_label("Direct sampling")
                    .selected_text(format!("{:?}", src.direct))
                    .show_ui(ui, |ui| {
                        for mode in [Direct::Off, Direct::I, Direct::Q] {
                            ui.selectable_value(&mut src.direct,mode,format!("{mode:?}"));
                        }
                    });
                if src.kind == Input::Rtl {
                    ui.small("I/Q below 28.8 MHz requires compatible wiring. Leave Off for Blog V4.");
                }
            }
            let can_power = native && match src.address.as_str() {
                "bladerf" | "hackrf" | "airspy" | "hydrasdr" => true,
                "sdrplay" => src.bias_tee || (!src.hardware.high_z &&
                    self.rsp_model.is_none_or(|m|matches!(m,2|3|4|6|7|255))),
                _ => false,
            };
            if src.kind == Input::Rtl || can_power {
                    if src.bias_tee {
                        if ui.button("Disable bias tee").clicked() { src.bias_tee = false; }
                    } else if self.confirm_bias {
                        ui.colored_label(ink(ui,AMBER),"Bias tee applies DC to the antenna port. Enable only for compatible equipment.");
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Enable DC power").clicked() {
                                src.bias_tee = true;
                                self.confirm_bias = false;
                            }
                            if ui.button("Cancel").clicked() { self.confirm_bias = false; }
                        });
                    } else if ui.add_enabled(live,Button::new("Bias tee…")).clicked() {
                        self.confirm_bias = true;
                    }
            }
        });
        if (rtl || native || matches!(src.kind, Input::Spyserver | Input::Soapy))
            && *src != before
            && let Some(session) = &self.session
        {
            let _ = session.commands.send(Control::Hardware(src.clone()));
        }
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        if ui
            .add_enabled(
                !live,
                egui::Checkbox::new(
                    &mut self.prefs.background,
                    "Keep receiving with screen locked",
                ),
            )
            .changed()
            && self.prefs.background
            && let Err(e) = self.usb.request_notifications()
        {
            self.note = e.to_string();
        }
        #[cfg(feature = "audio")]
        if ui.checkbox(&mut s.audio, "Play audio").changed()
            && let Some(session) = &self.session
        {
            let _ = session.commands.send(Control::Playback(s.audio));
        }
        ui.add_enabled_ui(
            self.tools.field.unlocked() && (!live || s.extra.rig_if != 0 || tunable(src.kind)),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label("Center");
                    ui.add(
                        DragValue::new(&mut s.tuning.center)
                            .speed(self.prefs.step)
                            .range(0..=100000000000u64)
                            .suffix(" Hz"),
                    );
                });
            },
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.tuning.swap, "Swap I/Q");
            ui.checkbox(&mut s.tuning.dc_block, "Block DC");
        });
        if live {
            ui.small("Stop to change the input.");
        }
    }
    pub(super) fn channel_controls(&mut self, ui: &mut Ui, index: usize) {
        let v = &mut self.prefs.settings.tuning.vfos[index];
        if !self.prefs.separate_panels {
            field(ui, "Receiver name", &mut v.name);
        }
        ui.horizontal(|ui| {
            if !self.tools.field.unlocked() {
                ui.disable();
            }
            ui.label("Offset");
            let step = match v.snap_hz {
                0 => self.prefs.step,
                n => n as i32,
            };
            offset_control(ui, &mut v.offset, step, self.rate);
            if ui.button("Zero").clicked() {
                v.offset = 0;
            }
        });
        if matches!(v.mode, Mode::WFM | Mode::NFM) {
            ui.checkbox(&mut v.fm_follow_bandwidth, "FM deviation follows bandwidth");
        }
        if v.mode != Mode::RAW {
            ui.checkbox(&mut v.adjacent, "Reject adjacent carrier")
                .on_hover_text(
                    "Experimental. Suppress one dominant carrier outside this passband.",
                );
            if v.mode == Mode::WFM {
                ui.checkbox(&mut v.multipath, "FM multipath correction")
                    .on_hover_text("Experimental. Reduce short echoes on strong stations.");
            }
            ui.checkbox(&mut v.auto_nr, "Automatic noise reduction")
                .on_hover_text("Adjusts from 0 to 65% using the noise around this channel.");
            if !v.auto_nr {
                ui.add(
                    Slider::new(&mut v.adaptive, 0..=100)
                        .suffix("%")
                        .text("Noise reduction"),
                );
            }
            if v.mode == Mode::AM {
                ui.checkbox(&mut v.sync_am, "Synchronous AM");
            }
            if matches!(
                v.mode,
                Mode::AM | Mode::NFM | Mode::USB | Mode::LSB | Mode::DSB
            ) {
                ui.checkbox(&mut v.auto_notch, "Automatic notch")
                    .on_hover_text("Suppress sustained whistles");
            }
        }
        if matches!(v.mode, Mode::WFM | Mode::NFM | Mode::AM) {
            ui.checkbox(&mut v.afc, "Automatic frequency correction");
            if v.afc
                && let Some((hz, _)) = self.assistance.get(index)
            {
                ui.label(format!("Carrier offset {hz:+.0} Hz"));
            }
        }
        if v.mode == Mode::CW {
            let mut on = v.morse_wpm > 0;
            if ui.checkbox(&mut on, "Decode Morse").changed() {
                v.morse_wpm = if on { 20 } else { 0 };
            }
            if on {
                ui.add(Slider::new(&mut v.morse_wpm, 5..=50).text("Words per minute"));
                if let Some((_, s)) = self.assistance.get(index) {
                    ui.monospace(s);
                }
            }
        }
        if v.mode == Mode::RAW {
            ui.checkbox(&mut v.raw_rate_lock, "Match audio rate (up to 192 kHz)");
            let x = &self.prefs.settings.extra;
            let id = v.port_device.or(x.portaudio_device);
            let monitor = if x.portaudio {
                *x.speaker_rates
                    .get(&format!("portaudio:{id:?}"))
                    .unwrap_or(&x.portaudio_rate)
            } else {
                *x.speaker_rates.get(&v.output).unwrap_or(&48000)
            };
            let actual = self.monitor_rates.get(index).copied().flatten();
            v.match_monitor(actual.unwrap_or(monitor));
            let device = match actual {
                Some(hz) => format!("Monitor {hz} Hz"),
                None if self.session.is_some() => "Monitor inactive".into(),
                None => format!("Configured monitor {monitor} Hz"),
            };
            ui.small(format!("{device}. The mixer and plugins use 48000 Hz. Record I/Q to preserve the capture rate."));
        }
        ui.horizontal(|ui| {
            ui.label("Bandwidth");
            ui.add_enabled(
                !(v.mode == Mode::RAW && v.raw_rate_lock),
                DragValue::new(&mut v.bandwidth)
                    .clamp_existing_to_range(false)
                    .speed(100)
                    .range(v.mode.min_bandwidth()..=v.mode.max_bandwidth())
                    .suffix(" Hz"),
            );
        });
        ui.collapsing("Tuning and audio filters", |ui| {
            ui.add(
                DragValue::new(&mut v.snap_hz)
                    .range(0..=1000000)
                    .prefix("VFO step ")
                    .suffix(" Hz"),
            );
            ui.add(
                DragValue::new(&mut v.high_pass)
                    .range(0..=20000)
                    .prefix("High pass ")
                    .suffix(" Hz"),
            );
            ui.add(
                DragValue::new(&mut v.low_pass)
                    .range(0..=22000)
                    .prefix("Low pass ")
                    .suffix(" Hz"),
            );
            ui.small("Zero inherits the dial step or bypasses a filter.");
        });
        ui.add(Slider::new(&mut v.volume, 0.0..=1.0).text("Volume"));
        ui.checkbox(&mut v.hysteresis, "Squelch hysteresis (3 dB)");
        ui.checkbox(&mut v.soft_gate, "Fade squelch (5 ms)");
        ui.checkbox(&mut v.auto_squelch, "Automatic squelch")
            .on_hover_text(
                "Open 8 dB above estimated channel noise. Uncheck to restore your manual setting.",
            );
        ui.add_enabled(
            !v.auto_squelch,
            Slider::new(&mut v.squelch, -120.0..=0.)
                .integer()
                .text("Squelch"),
        );
        if v.mode != Mode::RAW {
            ui.checkbox(&mut v.agc, "Audio AGC");
            if v.agc {
                ui.add(
                    Slider::new(&mut v.attack_ms, 0.1..=500.)
                        .logarithmic(true)
                        .text("Attack · ms"),
                );
                ui.add(
                    Slider::new(&mut v.decay_ms, 1.0..=5000.)
                        .logarithmic(true)
                        .text("Decay · ms"),
                );
                if v.mode == Mode::AM {
                    ui.checkbox(&mut v.carrier_agc, "Track AM carrier");
                }
            }
        }
        if matches!(v.mode, Mode::WFM | Mode::NFM) {
            if v.mode == Mode::WFM {
                ui.checkbox(&mut v.stereo, "FM stereo");
                ui.checkbox(&mut v.decode_rds, "Decode RDS");
                if v.decode_rds {
                    ui.checkbox(&mut v.incremental_rds, "Show partial RDS text");
                    if let Some(values) = self.rds_symbols.get(index)
                        && !values.is_empty()
                    {
                        ui.collapsing("RDS symbols", |ui| symbol_plot(ui, values));
                    }
                    use crate::rds::Region;
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut v.rds_region,
                            Region::NorthAmerica,
                            "RBDS · N. America",
                        );
                        ui.selectable_value(&mut v.rds_region, Region::Europe, "RDS · Europe");
                    });
                    if let Some(Some(d)) = self.details.get(index) {
                        ui.small(d.summary(v.rds_region));
                    } else {
                        ui.small("Waiting for valid RDS groups");
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.label("De-emphasis");
                for tau in [0, 22, 50, 75] {
                    ui.selectable_value(&mut v.deemphasis, tau, format!("{tau} µs"));
                }
            });
        }
        ui.add(
            Slider::new(&mut v.blanker_db, 0..=40)
                .text("Blanker dB")
                .custom_formatter(|n, _| {
                    if n == 0. {
                        "Off".into()
                    } else {
                        format!("{n:.0}")
                    }
                }),
        );
        if matches!(v.mode, Mode::NFM | Mode::WFM) {
            use crate::filters::NrPreset;
            let old = v.nr_preset;
            ComboBox::from_label("IF preset")
                .selected_text(format!("{:?}", v.nr_preset))
                .show_ui(ui, |ui| {
                    for p in [
                        NrPreset::Custom,
                        NrPreset::Narrow,
                        NrPreset::Voice,
                        NrPreset::NoaaApt,
                        NrPreset::Broadcast,
                    ] {
                        ui.selectable_value(&mut v.nr_preset, p, format!("{p:?}"));
                    }
                });
            if old != v.nr_preset {
                v.fm_nr = v.nr_preset.strength();
            }
            ui.add(
                Slider::new(&mut v.fm_nr, 0..=100)
                    .suffix("%")
                    .text("FM IF noise filter"),
            );
        }
        if v.mode == Mode::NFM {
            let label = |t: Option<u16>| match t {
                None => "Off".to_owned(),
                Some(0) => "Monitor".to_owned(),
                Some(crate::filters::ANY_TONE) => "Any tone".to_owned(),
                Some(t) => format!("{:.1} Hz", t as f32 / 10.),
            };
            ComboBox::from_label("CTCSS")
                .selected_text(label(v.ctcss))
                .show_ui(ui, |ui| {
                    for t in [None, Some(0), Some(crate::filters::ANY_TONE)]
                        .into_iter()
                        .chain(crate::filters::TONES.into_iter().map(Some))
                    {
                        if ui.selectable_value(&mut v.ctcss, t, label(t)).changed() {
                            v.dcs = None;
                        }
                    }
                });
            if v.dcs == Some(crate::dcs::MONITOR)
                && let Some((_, s)) = self.assistance.get(index)
            {
                ui.monospace(s)
                    .on_hover_text("Normal and inverted codes can describe the same signal.");
            }
            ComboBox::from_label("DCS")
                .selected_text(v.dcs.map(crate::dcs::label).unwrap_or("Off".into()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut v.dcs, None, "Off");
                    if ui
                        .selectable_value(&mut v.dcs, Some(crate::dcs::MONITOR), "Monitor")
                        .changed()
                    {
                        v.ctcss = None;
                    }
                    for &code in crate::dcs::CODES {
                        ui.horizontal(|ui| {
                            for n in [code, -code] {
                                if ui
                                    .selectable_value(&mut v.dcs, Some(n), crate::dcs::label(n))
                                    .changed()
                                {
                                    v.ctcss = None;
                                }
                            }
                        });
                    }
                });
        }
        #[cfg(feature = "audio")]
        ui.collapsing("Speaker routing", |ui| {
            ui.horizontal_wrapped(|ui| {
                for r in [Route::Stereo, Route::Left, Route::Right, Route::Silent] {
                    ui.selectable_value(&mut v.route, r, format!("{r:?}"));
                }
            });
            ui.small("Silent keeps this VFO in recordings and network audio.");
            #[cfg(not(target_os = "android"))]
            {
                if self.prefs.settings.extra.portaudio {
                    let x = &mut self.prefs.settings.extra;
                    if ui.button("List PortAudio outputs").clicked() {
                        match crate::native::playback::Port::devices() {
                            Ok(d) => self.pa_devices = d,
                            Err(e) => self.note = e.to_string(),
                        }
                    }
                    egui::ComboBox::from_label("Channel output")
                        .selected_text(
                            v.port_device
                                .map_or("Use main output".to_string(), |id| format!("Output {id}")),
                        )
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut v.port_device, None, "Use main output");
                            for (id, name) in &self.pa_devices {
                                ui.selectable_value(&mut v.port_device, Some(*id), name);
                            }
                        });
                    let id = v.port_device.or(x.portaudio_device);
                    let key = format!("portaudio:{id:?}");
                    ui.add_enabled_ui(self.session.is_none(), |ui| {
                        if ui.button("Check supported rates").clicked() {
                            match crate::native::playback::Port::rates(id) {
                                Ok(r) => self.rates = Some((key.clone(), r)),
                                Err(e) => self.note = e.to_string(),
                            }
                        }
                        if let Some((_, rates)) = self.rates.as_ref().filter(|(k, _)| k == &key) {
                            let mut choice = x.speaker_rates.get(&key).copied();
                            egui::ComboBox::from_label("Device rate")
                                .selected_text(format!("{} Hz", choice.unwrap_or(x.portaudio_rate)))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut choice, None, "Use main rate");
                                    for &rate in rates {
                                        ui.selectable_value(
                                            &mut choice,
                                            Some(rate),
                                            format!("{rate} Hz"),
                                        );
                                    }
                                });
                            if let Some(hz) = choice {
                                x.speaker_rates.insert(key, hz);
                            } else {
                                x.speaker_rates.remove(&key);
                            }
                        }
                    });
                } else {
                    if ui.button("Refresh audio outputs").clicked() {
                        self.rates = None;
                        match crate::audio::output_names() {
                            Ok(names) => self.outputs = names,
                            Err(e) => self.note = e.to_string(),
                        }
                    }
                    ComboBox::from_id_salt("audio-device")
                        .width(ui.available_width())
                        .selected_text(if v.output.is_empty() {
                            "System default"
                        } else {
                            &v.output
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut v.output, String::new(), "System default");
                            for name in &self.outputs {
                                ui.selectable_value(&mut v.output, name.clone(), name);
                            }
                        });
                    ui.add_enabled_ui(!self.prefs.settings.extra.portaudio, |ui| {
                        if self
                            .rates
                            .as_ref()
                            .is_none_or(|(name, _)| name != &v.output)
                        {
                            let rates = crate::audio::output_rates(&v.output).unwrap_or_else(|e| {
                                self.note = e.to_string();
                                vec![]
                            });
                            self.rates = Some((v.output.clone(), rates));
                        }
                        let saved = &mut self.prefs.settings.extra.speaker_rates;
                        let mut choice = saved.get(&v.output).copied();
                        ComboBox::from_label("Output rate")
                            .selected_text(choice.map_or("Auto".into(), |n| format!("{n} Hz")))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut choice, None, "Auto");
                                if let Some((_, rates)) = &self.rates {
                                    for &hz in rates {
                                        ui.selectable_value(
                                            &mut choice,
                                            Some(hz),
                                            format!("{hz} Hz"),
                                        );
                                    }
                                }
                            });
                        if choice != saved.get(&v.output).copied()
                            && let Some(session) = &self.session
                        {
                            let _ = session
                                .commands
                                .send(Control::SpeakerRate(v.output.clone(), choice));
                        }
                        if let Some(hz) = choice {
                            saved.insert(v.output.clone(), hz);
                        } else {
                            saved.remove(&v.output);
                        }
                    });
                }
            }
        });
        if v.mode == Mode::CW {
            ui.add(Slider::new(&mut v.pitch, 200..=1800).text("Pitch · Hz"));
        }
    }
    fn record_controls(&mut self, ui: &mut Ui) {
        self.archive_ui(ui);
        self.planning(ui);
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        if ui
            .add_enabled(
                self.session.is_none(),
                egui::Button::new("Export WAV from app folder"),
            )
            .clicked()
            && let Err(e) = self.usb.documents(92)
        {
            self.note = e.to_string();
        }
        field(
            ui,
            "Recorder name",
            &mut self.prefs.settings.extra.recorder_name,
        );
        if let Some(session) = &self.session {
            let s = &mut self.prefs.settings;
            for (i, m) in self.meters.iter().enumerate() {
                ui.push_id(("meter", i), |ui| {
                    let name = if i == 0 {
                        format!("Main recorder {}", s.extra.recorder_name)
                    } else {
                        format!(
                            "Recorder {i} {}",
                            s.extra.recorders.get(i - 1).map_or("", |j| j.name.as_str())
                        )
                    };
                    if m.recording {
                        let t = m.seconds as u64;
                        ui.label(format!(
                            "{name}  {:02}:{:02}:{:02}",
                            t / 3600,
                            t / 60 % 60,
                            t % 60
                        ));
                        for (side, peak) in ["L", "R"].into_iter().zip(m.peaks) {
                            let db = 20. * peak.max(0.0001).log10();
                            ui.add(
                                egui::ProgressBar::new((db + 80.) / 80.)
                                    .text(format!("{side}  {db:.1} dBFS")),
                            );
                        }
                    }
                    if i == 0 {
                        return;
                    }
                    if s.extra.rig_meteor.is_none()
                        && s.extra.rig_recorder == i
                        && !s.rigctl.is_empty()
                        && !s.extra.rig_record_dir.is_empty()
                    {
                        return;
                    }
                    let Some(job) = s.extra.recorders.get_mut(i - 1) else {
                        return;
                    };
                    if ui
                        .button(if m.recording {
                            format!("Stop {name}")
                        } else {
                            format!("Start {name}")
                        })
                        .clicked()
                    {
                        let _ = session
                            .commands
                            .send(Control::Recorder(i, (!m.recording).then(|| job.clone())));
                    }
                });
            }
        }

        ui.add_enabled_ui(!self.stopping && !self.waiting_usb(), |ui| {
            let s = &mut self.prefs.settings;
            ui.small(format!("Extra recorders   {}",s.extra.recorders.len()));
            if ui.button("Add recorder").clicked() {
                if let Some(session) = &self.session {
                    let _ = session.commands.send(Control::AddRecorder);
                }
                s.extra.recorders.push(crate::options::RecorderProfile {
                    options: s.recording,
                    template: self.prefs.record_template.clone(),
                    utc: self.prefs.record_utc,
                    baseband: self.prefs.record_baseband,
                    ..Default::default()
                });
            }
            let mut remove = None;
            for (i, job) in s.extra.recorders.iter_mut().enumerate() {
                let header = egui::CollapsingHeader::new(format!("Recorder {} {}", i + 1, job.name))
                    .id_salt(("recorder", i));
                header.show(ui, |ui| {
                    field(ui, "Recorder name", &mut job.name);
                    if s.extra.rig_meteor.is_none() && s.extra.rig_recorder == i + 1
                        && !s.rigctl.is_empty()
                        && !s.extra.rig_record_dir.is_empty()
                    {
                        ui.label("Rigctl controls this recorder. File names are generated in the remote folder.");
                        for (label, path) in [("Audio", &mut job.audio), ("I/Q", &mut job.iq)] {
                            let mut enabled = !path.is_empty();
                            if ui.checkbox(&mut enabled, label).changed() {
                                *path = if enabled {
                                    format!("recorder-{}-{label}.wav", i + 1).replace('/', "")
                                } else {
                                    String::new()
                                };
                            }
                        }
                        if job.audio.is_empty() && job.iq.is_empty() {
                            ui.small("Defaults to audio");
                        }
                    } else {
                        ui.checkbox(&mut job.enabled, "Record on Start");
                        field(ui, "New audio WAV", &mut job.audio);
                        field(ui, "New I/Q WAV", &mut job.iq);
                        recorder_template_controls(ui, job, &s.tuning, &self.prefs.record_dir, &mut self.note);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut job.options.vfo, None, "Mix");
                        for (j,receiver) in s.tuning.vfos.iter().enumerate() {
                            ui.selectable_value(
                                &mut job.options.vfo,
                                Some(j),
                                receiver.label(j),
                            );
                        }
                    });
                    for (label, val) in [
                        ("Audio", &mut job.options.audio),
                        ("I/Q", &mut job.options.iq),
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(label);
                            for fmt in Encoding::ALL {
                                ui.selectable_value(val, fmt, format!("{fmt:?}"));
                            }
                        });
                    }
                    super::planner::rate(ui,&mut job.options.audio_rate);ui.checkbox(&mut job.options.muted, "Mute recording");
                    ui.checkbox(&mut job.options.mono, "Mono");
                    ui.add(Slider::new(&mut job.options.gain_db, -120.0..=24.).text("Gain (dB)"));
                    let removable = self.session.is_none() || i >= s.extra.rig_recorder;
                    if ui.add_enabled(removable, Button::new("Remove recorder")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                if let Some(session) = &self.session {
                    let _ = session.commands.send(Control::RemoveRecorder(i + 1));
                    self.meters.clear();
                }
                s.extra.recorders.remove(i);
                forget_panel(
                    &mut self.prefs.instance_order, &mut self.prefs.instance_open,
                    &mut self.layout_epoch, "recorder", i + 1,
                );
                let target = &mut s.extra.rig_recorder;
                if *target == i + 1 {
                    *target = 0;
                } else if *target > i + 1 {
                    *target -= 1;
                }
            }
        });
        ui.add_enabled_ui(self.recording == Paths::default(), |ui| {
            let options = &mut self.prefs.settings.recording;
            super::planner::rate(ui, &mut options.audio_rate);
            ui.small(format!(
                "Baseband I/Q {} S/s.",
                if self.session.is_some() {
                    self.rate
                } else {
                    self.prefs.settings.source.rate / self.prefs.settings.extra.decimate.max(1)
                }
            ));
            ComboBox::from_label("Record audio")
                .selected_text(options.vfo.map_or("Mix".to_owned(), |i| {
                    self.prefs
                        .settings
                        .tuning
                        .vfos
                        .get(i)
                        .map_or_else(|| "Unavailable".to_string(), |v| v.label(i))
                }))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut options.vfo, None, "Mix");
                    for (i, receiver) in self.prefs.settings.tuning.vfos.iter().enumerate() {
                        ui.selectable_value(&mut options.vfo, Some(i), receiver.label(i));
                    }
                });
            for (label, enc) in [
                ("Audio WAV", &mut options.audio),
                ("I/Q WAV", &mut options.iq),
            ] {
                ComboBox::from_label(label)
                    .selected_text(format!("{enc:?}"))
                    .show_ui(ui, |ui| {
                        for e in Encoding::ALL {
                            ui.selectable_value(enc, e, format!("{e:?}"));
                        }
                    });
            }
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut options.muted, "Mute recording");
                ui.checkbox(&mut options.mono, "Mono audio");
                ui.checkbox(&mut options.skip_silence, "Skip silence");
            });
            ui.add(Slider::new(&mut options.gain_db, -120.0..=24.).text("Audio gain · dB"));
            if options.skip_silence {
                ui.add(Slider::new(&mut options.threshold_db, -110.0..=0.).text("Gate dBFS"));
                ui.add(
                    DragValue::new(&mut options.hang_ms)
                        .range(0..=60000)
                        .suffix(" ms tail"),
                );
            }
        });
        ui.add_enabled(
            self.recording == crate::sink::Paths::default(),
            DragValue::new(&mut self.prefs.settings.recording.split_mib)
                .range(0..=4096)
                .prefix("Split WAV at ")
                .suffix(" MiB (0 off)"),
        );
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        let selected = {
            let cache = &mut self.tools.field.folder;
            if cache
                .as_ref()
                .is_none_or(|(t, _)| t.elapsed().as_secs() >= 1)
            {
                *cache = Some((Instant::now(), self.usb.documents(95).unwrap_or_default()));
            }
            let chosen = cache.as_ref().unwrap().1.clone();
            ui.add_enabled_ui(self.session.is_none() && !self.waiting_usb(), |ui| {
                if ui.button("Choose WAV folder").clicked()
                    && let Err(e) = self.usb.documents(93)
                {
                    self.note = e.to_string();
                }
                if !chosen.is_empty()
                    && ui.button("Use app folder").clicked()
                    && let Err(e) = self.usb.documents(94)
                {
                    self.note = e.to_string();
                }
            });
            if !chosen.is_empty() {
                ui.label(format!("WAV folder: {chosen}"));
                ui.small("Open these recordings in Files. Space depends on the selected provider. SigMF stays in the app folder.");
            }
            !chosen.is_empty()
        };
        #[cfg(not(all(target_os = "android", feature = "gui", feature = "rtl")))]
        let selected = false;
        if !selected {
            self.space_ui(ui);
            field(ui, "Output directory", &mut self.prefs.record_dir);
            picker::browse(ui, &mut self.prefs.record_dir, true);
        }
        field(ui, "WAV file name", &mut self.prefs.record_template);
        ui.small("{kind}  {date}  {time}  {ms}  {hz}  {vfo}  {mode}");
        ui.checkbox(&mut self.prefs.record_utc, "UTC time");
        ui.horizontal_wrapped(|ui| {
            ui.label("Default recording");
            ui.selectable_value(&mut self.prefs.record_baseband, false, "Audio");
            ui.selectable_value(&mut self.prefs.record_baseband, true, "Baseband");
        });
        match crate::sink::recording_name(
            &self.prefs.record_template,
            self.prefs.record_utc,
            !self.prefs.record_baseband,
            &self.prefs.settings,
            SystemTime::now(),
        ) {
            Ok(n) => {
                ui.small(n);
            }
            Err(e) => {
                ui.colored_label(ink(ui, AMBER), e.to_string());
            }
        }
        self.record_buttons(ui);
    }
    fn record_buttons(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(
            self.session.is_some() && !self.stopping && !self.preparing,
            |ui| {
                ui.horizontal(|ui| {
                    let mut choices = [(true, "Audio"), (false, "Baseband")];
                    if self.prefs.record_baseband {
                        choices.reverse();
                    }
                    for (audio, label) in choices {
                        if audio
                            && self.prefs.settings.tuning.vfos.iter().all(|v| v.disabled)
                            && self.recording.audio.is_none()
                        {
                            continue;
                        }
                        let file = if audio {
                            &mut self.recording.audio
                        } else {
                            &mut self.recording.iq
                        };
                        if ui
                            .selectable_label(
                                file.is_some(),
                                if file.is_some() {
                                    format!("Stop {label}")
                                } else if audio != self.prefs.record_baseband {
                                    format!("Record {label}")
                                } else {
                                    label.to_owned()
                                },
                            )
                            .clicked()
                        {
                            *file = if file.is_some() {
                                None
                            } else {
                                match crate::sink::recording_name(
                                    &self.prefs.record_template,
                                    self.prefs.record_utc,
                                    audio,
                                    &self.prefs.settings,
                                    SystemTime::now(),
                                ) {
                                    Ok(name) => {
                                        Some(PathBuf::from(&self.prefs.record_dir).join(name))
                                    }
                                    Err(e) => {
                                        self.note = e.to_string();
                                        continue;
                                    }
                                }
                            };
                            self.send(Control::Record(
                                self.recording.clone(),
                                self.prefs.settings.recording,
                            ));
                        }
                    }
                });
            },
        );
    }
    fn range_controls(&mut self, ui: &mut Ui) {
        self.watch_ui(ui);
        ui.collapsing("Band occupancy", |ui| {
            ui.horizontal_wrapped(|ui| {
                for n in [1, 5, 15] {
                    ui.selectable_value(&mut self.band_minutes, n, format!("{n} min"));
                }
                if ui.button("Clear").clicked() {
                    self.band.0.clear();
                }
            });
            ui.small(
                "Active share of observed time during a scan. Skipped channels are not measured.",
            );
            egui::ScrollArea::vertical()
                .max_height(165.)
                .show(ui, |ui| {
                    let history = self.band.timeline(self.band_minutes);
                    ui.small("Oldest to newest. Green = active, gray = quiet, blank = unobserved.");
                    for (hz, pct) in self.band.rows(self.band_minutes) {
                        ui.add(
                            egui::ProgressBar::new((pct / 100.) as f32)
                                .text(format!("{:.6} MHz   {pct:.1}%", hz as f64 / 1e6)),
                        );
                        if let Some(bins) = history.get(&hz) {
                            let (r, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 8.),
                                egui::Sense::hover(),
                            );
                            let width = r.width() / 30.;
                            for (i, &b) in bins.iter().enumerate().filter(|(_, b)| **b > 0) {
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(
                                        r.min + egui::vec2(i as f32 * width, 0.),
                                        egui::vec2((width - 1.).max(1.), 8.),
                                    ),
                                    1.,
                                    if b == 2 { MINT } else { egui::Color32::GRAY },
                                );
                            }
                        }
                    }
                });
        });
        if !self.scanning_range
            && self.scan.is_none()
            && ui
                .add_enabled(
                    self.session.is_some() && self.tools.field.unlocked() && !self.stopping,
                    Button::new("Find strongest NOAA weather channel"),
                )
                .clicked()
        {
            self.weather = true;
            self.scanning_range = true;
            self.send(Control::Weather(self.active));
        }
        if (self.scanning_range || self.scan.is_some()) && !self.weather {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if self.hold { "Resume scan" } else { "Hold" })
                    .clicked()
                {
                    self.hold = !self.hold;
                    self.send(Control::Hold(self.hold))
                }
                let t = &self.prefs.settings.tuning;
                let hz = if self.scanning_range {
                    self.scan_state.map(|v| v.0)
                } else {
                    Some(
                        t.center
                            .saturating_add_signed(t.vfos[self.active].offset.into()),
                    )
                };
                for (permanent, label) in
                    [(false, "Exclude this session"), (true, "Always exclude")]
                {
                    if let Some(hz) = hz
                        && ui.button(label).clicked()
                    {
                        if permanent {
                            self.prefs.lockouts.insert(hz);
                        } else {
                            self.temporary.insert(hz);
                        }
                        self.send(Control::Lockouts(self.lockouts()));
                        if let Some((i, _)) = self.scan {
                            self.hold = false;
                            self.scan = Some((i, Instant::now()));
                            self.step_bookmark(i)
                        }
                    }
                }
            });
        }
        if !self.temporary.is_empty() || !self.prefs.lockouts.is_empty() {
            ui.collapsing("Excluded frequencies", |ui| {
                for hz in self.lockouts() {
                    let kind = if self.prefs.lockouts.contains(&hz) {
                        "saved"
                    } else {
                        "session"
                    };
                    if ui.button(format!("Restore {hz} Hz ({kind})")).clicked() {
                        self.temporary.remove(&hz);
                        self.prefs.lockouts.remove(&hz);
                        self.send(Control::Lockouts(self.lockouts()))
                    }
                }
            });
        }
        let plan = &mut self.prefs.scan_range;
        ui.add_enabled_ui(!self.scanning_range, |ui| {
            for (label, value, min) in [
                ("Start", &mut plan.start, 0),
                ("Stop", &mut plan.stop, 0),
                ("Step", &mut plan.step, 1),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(
                        DragValue::new(value)
                            .range(min..=100_000_000_000u64)
                            .speed(1000)
                            .suffix(" Hz"),
                    );
                });
            }
            ui.add(
                DragValue::new(&mut plan.dwell_ms)
                    .range(100..=60000)
                    .suffix(" ms dwell"),
            );
            ui.add(
                DragValue::new(&mut plan.linger_ms)
                    .range(0..=60000)
                    .suffix(" ms linger"),
            );
            ui.checkbox(&mut plan.adaptive,"Adaptive scan").on_hover_text("Measure noise and skip continuous carriers for one sweep after 15 seconds or two dwell periods.");
            ui.checkbox(&mut plan.reverse, "Scan downward");
            ui.checkbox(&mut plan.fft_search, "Skip quiet channels using FFT");
            if plan.fft_search {
                ui.add(Slider::new(&mut plan.passband_pct, 1..=100).text("Passband %"));
            }
        });
        let changed = ui
            .add_enabled(
                !plan.adaptive,
                Slider::new(
                    &mut plan.threshold,
                    crate::scan::ScanRange::MIN_THRESHOLD..=0.,
                )
                .text("Hold dBFS"),
            )
            .changed();
        let plan = *plan;
        if changed && self.scanning_range {
            self.send(Control::ScanThreshold(plan.threshold));
        }
        if !self.scanning_range {
            ui.label("Idle");
        }
        if self.scanning_range {
            ui.horizontal(|ui| {
                if ui.button("Stop scan").clicked() {
                    self.scanning_range = false;
                    self.send(Control::Scan(None));
                }
                if self.weather {
                    return;
                }
                for (reverse, dir) in [(true, "↓"), (false, "↑")] {
                    if ui.selectable_label(plan.reverse == reverse, dir).clicked() {
                        self.prefs.scan_range.reverse = reverse;
                        self.send(Control::Direction(reverse));
                    }
                }
                if ui.button("Skip").clicked() {
                    self.send(Control::Skip);
                }
            });
        } else if ui
            .add_enabled(
                self.tools.field.unlocked()
                    && self.session.is_some()
                    && !self.stopping
                    && self.scan.is_none(),
                Button::new(format!("Scan on VFO {}", self.active + 1)),
            )
            .clicked()
        {
            self.scanning_range = true;
            self.send(Control::Scan(Some((self.active, plan))));
            self.send(Control::Lockouts(self.lockouts()));
        }
    }
    fn display_controls(&mut self, ui: &mut Ui) {
        let p = &mut self.prefs;
        let before = p.theme;
        ui.horizontal_wrapped(|ui| {
            for (i, l) in ["Default", "Light", "Dark", "High contrast"]
                .into_iter()
                .enumerate()
            {
                ui.selectable_value(&mut p.theme, i as u8, l);
            }
        });
        for (i, t) in self.themes.iter().enumerate() {
            ui.selectable_value(&mut p.theme, 4 + i as u8, &t.name);
        }
        ui.checkbox(&mut p.digit_tuning, "Tune individual digits");
        ui.collapsing("Custom themes, bands and palettes", |ui| {
            field(ui, "Resources folder", &mut p.resource_dir);
            picker::browse(ui, &mut p.resource_dir, true);
            if ui.button("Load resources").clicked() {
                let result = if p.resource_dir.is_empty() {
                    Ok(assets::Resources::default())
                } else {
                    assets::read_dir(std::path::Path::new(&p.resource_dir))
                };
                match result {
                    Ok(mut bundle) => {
                        (self.plans, self.palettes) = assets::load();
                        p.theme = 0;
                        p.plan = if bundle.plans.is_empty() {
                            7
                        } else {
                            self.plans.len()
                        };
                        p.palette = if bundle.palettes.is_empty() {
                            10
                        } else {
                            self.palettes.len()
                        };
                        self.themes = bundle.themes;
                        if !self.themes.is_empty() {
                            p.theme = 4;
                        }
                        self.plans.append(&mut bundle.plans);
                        self.palettes.append(&mut bundle.palettes);
                        self.scope.scale = None;
                        style(ui.ctx(), p.theme, &self.themes);
                    }
                    Err(e) => self.note = format!("{e:#}"),
                }
            }
        });
        if before != p.theme {
            style(ui.ctx(), p.theme, &self.themes);
        }
        ui.horizontal(|ui| {
            ui.collapsing("Channel colors", |ui| {
                for (i, v) in p.settings.tuning.vfos.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.color_edit_button_srgb(&mut p.colors[i]);
                        ui.label(v.label(i));
                    });
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Auto Color")
                .on_hover_text("Assign a distinct color to each channel")
                .clicked()
            {
                p.colors = (0..p.colors.len()).map(auto_color).collect();
            }
            if ui.button("Reset All Colors").clicked() {
                p.colors = (0..p.colors.len()).map(channel_color).collect();
            }
        });
        ui.checkbox(&mut p.center_mode, "Tune center frequency");
        ui.checkbox(&mut p.station_overlay, "RDS on spectrum");
        ui.checkbox(&mut p.lock_menu, "Lock menu order");
        ui.checkbox(&mut p.separate_panels, "Separate instance panels");
        ui.collapsing("Keyboard and mouse", |ui| {
            for line in [
                "End   Start or stop",
                "F1 or Shift+F10   Toggle controls",
                "Home   Toggle waterfall",
                "Esc   Close controls",
                "Page Up / Down   Select channel",
                "Left / Right or wheel   Tune, or pan over the scale",
                "Shift   Ten steps",
                "Alt   One tenth of a step",
                "Ctrl / Cmd + wheel   Zoom",
                "Double-click   Reset zoom",
                "Drag filter edge   Resize",
                "Right drag   Pan",
                "Drag divider   Resize panels",
            ] {
                ui.label(line);
            }
            if ui.button("Reset scale").clicked() {
                p.scale = 1.;
                ui.ctx().set_zoom_factor(1.);
            }
        });
        let p = &mut self.prefs;
        if let Some((_, _, fps, skipped)) = self.refresh {
            ui.small(format!(
                "{fps:.1} FFT updates/s received   {skipped} skipped"
            ));
        }
        let previous = (p.settings.fft, p.settings.window, p.settings.fft_fps);
        ui.add_enabled_ui(!self.preparing, |ui| {
            ComboBox::from_label("FFT size")
                .selected_text(p.settings.fft.to_string())
                .show_ui(ui, |ui| {
                    for n in [
                        256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072, 262144,
                        524288,
                    ] {
                        ui.selectable_value(&mut p.settings.fft, n, n.to_string());
                    }
                });
            use crate::dsp::Window;
            ComboBox::from_label("Window")
                .selected_text(format!("{:?}", p.settings.window))
                .show_ui(ui, |ui| {
                    for w in [
                        Window::Rectangular,
                        Window::Hann,
                        Window::Blackman,
                        Window::Nuttall,
                    ] {
                        ui.selectable_value(&mut p.settings.window, w, format!("{w:?}"));
                    }
                });
            ui.add(
                Slider::new(&mut p.settings.fft_fps, 1..=crate::engine::MAX_FPS).text("FFT FPS"),
            );
        });
        let (size, window, fps) = (p.settings.fft, p.settings.window, p.settings.fft_fps);
        if (size, window, fps) != previous
            && let Some(session) = &self.session
        {
            let _ = session.commands.send(Control::Spectrum(size, window, fps));
        }
        ComboBox::from_label("Bands")
            .selected_text(&self.plans[p.plan].name)
            .show_ui(ui, |ui| {
                for (i, b) in self.plans.iter().enumerate() {
                    ui.selectable_value(&mut p.plan, i, &b.name);
                }
            });
        ComboBox::from_label("Colors")
            .selected_text(&self.palettes[p.palette].name)
            .show_ui(ui, |ui| {
                for (i, c) in self.palettes.iter().enumerate() {
                    ui.selectable_value(&mut p.palette, i, &c.name);
                }
            });
        ui.add(Slider::new(&mut p.floor, -160.0..=-10.).text("Floor"));
        ui.add(Slider::new(&mut p.range, 10.0..=-p.floor).text("Range"));
        ui.add(Slider::new(&mut p.smoothing, 0.05..=1.0).text("Response"));
        ui.add(Slider::new(&mut p.snr_response, 0.01..=1.).text("SNR response"));
        ui.checkbox(&mut p.waterfall, "Waterfall");
        if p.waterfall {
            ui.checkbox(&mut p.long_history,"Long waterfall history").on_hover_text("Combine neighboring bins at large FFT sizes to keep 768 rows. The spectrum keeps its full resolution.");
        }
        if p.waterfall && ui.checkbox(&mut p.full_waterfall_update,"Full Waterfall Update")
            .on_hover_text("Redraw previous rows when zoom, pan or colors change. Turn off to update only new rows.").changed() && p.full_waterfall_update {
            self.scope.scale=None;
        }
        ui.checkbox(&mut self.scope.measure, "Measure two spectrum points");
        if p.waterfall {
            ui.add(Slider::new(&mut p.split, 0.1..=0.9).text("Spectrum height"));
            ui.checkbox(&mut p.stamps, "Waterfall timestamps (UTC)");
            ui.add(Slider::new(&mut p.waterfall_stride, 1..=10).text("Frames / row"));
        }
        ui.checkbox(&mut p.hold, "Peak hold");
        if p.hold {
            ui.add(Slider::new(&mut p.decay, 0.0..=100.).text("Decay dB/s"));
        }
        ui.horizontal_wrapped(|ui| {
            for (i, n) in ["Below FFT", "Above FFT", "Hide bands"].iter().enumerate() {
                ui.selectable_value(&mut p.band_pos, i as u8, *n);
            }
        });
        if ui
            .add(Slider::new(&mut p.scale, 0.75..=4.0).text("UI scale"))
            .changed()
        {
            ui.ctx().set_zoom_factor(p.scale);
        }
        ui.add(
            Slider::new(
                &mut p.menu_width,
                240.0..=(ui.ctx().screen_rect().width() - 250.).max(240.),
            )
            .clamping(egui::SliderClamping::Edits)
            .text("Menu width"),
        );
    }
}
impl Radio {
    fn decoder_controls(&mut self, ui: &mut Ui, only: Option<usize>) {
        #[cfg(not(target_os = "android"))]
        if only.unwrap_or(0) == 0 {
            self.tools.images.ui(ui, &self.prefs.record_dir);
        }
        let grouped = !self.prefs.separate_panels;
        ui.add_enabled_ui(!self.stopping && !self.waiting_usb(), |ui| {
            let t = &mut self.prefs.settings.tuning;
            let colors = &mut self.prefs.colors;
            let x = &mut self.prefs.settings.extra;
            if grouped || only == Some(0) {
                let mut enabled = !x.decoder_disabled;
                if ui.checkbox(&mut enabled, "Enabled").changed() {
                    x.decoder_disabled = !enabled;
                }
                field(ui, "Decoder name", &mut x.decoder_name);
                Self::decoder_settings(ui, x, t, colors);
                if let Some(session) = &self.session
                    && ui.button("Apply main decoder").clicked()
                {
                    let _ = session.commands.send(Control::SetDecoder(
                        0,
                        Box::new(crate::options::DecoderProfile::capture(x)),
                    ));
                    self.decoded.remove(&0);
                    self.preview.remove(&0);
                    self.boards.remove(&0);
                }
            }
            if only.is_none() {
                ui.small(format!("Extra decoders   {}", x.decoders.len()));
                if ui.button("Add decoder").clicked() {
                    let mut job = crate::options::DecoderProfile::capture(x);
                    job.name.clear();
                    job.decoder_out.clear();
                    job.falcon_log.clear();
                    job.falcon_live = false;
                    if self.session.is_some() {
                        job.enabled = false;
                    }
                    x.decoders.push(job);
                }
            }
            let mut remove = None;
            for (i, job) in x.decoders.iter_mut().enumerate() {
                if !grouped && only != Some(i + 1) {
                    continue;
                }
                let title = format!(
                    "Decoder {} {} {:?} VFO {}",
                    i + 1,
                    job.name,
                    job.decoder,
                    job.decoder_vfo
                );
                let mut draw = |ui: &mut Ui| {
                    ui.checkbox(&mut job.enabled, "Enabled");
                    let mut opt = job.options();
                    field(ui, "Decoder name", &mut opt.decoder_name);
                    Self::decoder_settings(ui, &mut opt, t, colors);
                    let enabled = job.enabled;
                    *job = crate::options::DecoderProfile::capture(&opt);
                    job.enabled = enabled;
                    if let Some(session) = &self.session
                        && ui
                            .button(if job.enabled {
                                "Start or apply decoder"
                            } else {
                                "Stop decoder"
                            })
                            .clicked()
                    {
                        let _ = session
                            .commands
                            .send(Control::SetDecoder(i + 1, Box::new(job.clone())));
                        self.decoded.remove(&(i + 1));
                        self.preview.remove(&(i + 1));
                        self.boards.remove(&(i + 1));
                    }
                    if ui
                        .add_enabled(
                            self.session.is_none()
                                || x.rig_meteor.is_none_or(|target| target < i + 1),
                            Button::new("Remove decoder"),
                        )
                        .clicked()
                    {
                        remove = Some(i);
                    }
                };
                if grouped {
                    egui::CollapsingHeader::new(title)
                        .id_salt(("decoder", i))
                        .show(ui, draw);
                } else {
                    draw(ui);
                }
            }
            if let Some(i) = remove {
                if let Some(session) = &self.session {
                    let _ = session.commands.send(Control::RemoveDecoder(i + 1));
                    self.monitors.clear();
                    self.decoded.retain(|id, _| *id <= i);
                    self.preview.retain(|id, _| *id <= i);
                    self.boards.retain(|id, _| *id <= i);
                }
                x.rig_meteor = x.rig_meteor.and_then(|id| {
                    if id == i + 1 {
                        None
                    } else {
                        Some(id - usize::from(id > i + 1))
                    }
                });
                x.decoders.remove(i);
                forget_panel(
                    &mut self.prefs.instance_order,
                    &mut self.prefs.instance_open,
                    &mut self.layout_epoch,
                    "decoder",
                    i + 1,
                );
            }
        });
        if let Some(session) = &self.session {
            use crate::decoder::{LiveControl, Monitor};
            let x = &mut self.prefs.settings.extra;
            for live in &self.monitors {
                let i = live.id;
                if i > x.decoders.len() || (!grouped && only != Some(i)) {
                    continue;
                }
                ui.push_id(("decoder-live", i), |ui| {
                    let name = if i == 0 {
                        &x.decoder_name
                    } else {
                        &x.decoders[i - 1].name
                    };
                    ui.label(format!("Decoder {i} {name}"));
                    let send = |cmd| {
                        let _ = session.commands.send(Control::Decoder(i, cmd));
                    };
                    match live.state {
                        Monitor::Plot { kind, ref points } => {
                            use crate::decoder::Kind;
                            let kg = kind == Kind::KgStv;
                            ui.label(match kind {
                                Kind::KgStv => "KG-STV symbols",
                                Kind::Dab => "DAB differential constellation",
                                _ => "RyFi constellation",
                            });
                            let w = ui.available_width().clamp(48., 240.);
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(w, if kg { 112. } else { w }),
                                egui::Sense::hover(),
                            );
                            let paint = ui.painter_at(rect);
                            let mid = rect.center();
                            let grid = ui.visuals().weak_text_color();
                            paint.rect_filled(rect, 2., ui.visuals().extreme_bg_color);
                            let reference = |y| {
                                paint.hline(rect.x_range(), y, egui::Stroke::new(1_f32, grid));
                            };
                            if kg {
                                for value in [-1., 0., 1.] {
                                    reference(mid.y - value * rect.height() * 0.32);
                                }
                            } else {
                                reference(mid.y);
                                paint.vline(mid.x, rect.y_range(), egui::Stroke::new(1_f32, grid));
                            }
                            for (i, point) in points.iter().enumerate() {
                                let xy = if kg {
                                    egui::pos2(
                                        rect.left() + w * i as f32 / points.len() as f32,
                                        mid.y - point.re * rect.height() * 0.32,
                                    )
                                } else {
                                    mid + egui::vec2(point.re, -point.im) * w * 0.35
                                };
                                paint.circle_filled(xy, 1.4, ink(ui, MINT));
                            }
                        }
                        Monitor::Symbols {
                            ref signal,
                            ref values,
                            speech,
                            count,
                            missed,
                            ref history,
                        } => {
                            if speech {
                                ui.label(format!("M17   {count} frames   {missed} missed"));
                                if !signal.is_empty() {
                                    ui.label(signal);
                                }
                            } else {
                                ui.label(format!(
                                    "Falcon 9   {count} packets   {missed} skipped in preview"
                                ));
                            }
                            let mut lines =
                                ui.data_mut(|d| d.get_temp::<bool>(ui.id()).unwrap_or(true));
                            if ui.checkbox(&mut lines, "Reference lines").changed() {
                                ui.data_mut(|d| d.insert_temp(ui.id(), lines));
                            }
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 102.),
                                egui::Sense::hover(),
                            );
                            let paint = ui.painter_at(rect);
                            paint.rect_filled(rect, 2., BG);
                            let y = |v: f32| {
                                rect.center().y - v * rect.height() / if speech { 8. } else { 3. }
                            };
                            if lines {
                                for &v in if speech {
                                    &[-3., -1., 1., 3.][..]
                                } else {
                                    &[-1., 1.][..]
                                } {
                                    paint.hline(rect.x_range(), y(v), (1., Color32::GRAY));
                                }
                            }
                            for (j, &v) in values.iter().enumerate() {
                                if v.is_finite() {
                                    paint.circle_filled(
                                        egui::pos2(
                                            rect.left()
                                                + j as f32 * rect.width() / values.len() as f32,
                                            y(v),
                                        ),
                                        1.6,
                                        MINT,
                                    );
                                }
                            }
                            if !speech {
                                if ui.button("Clear GPS history").clicked() {
                                    send(LiveControl::ClearHistory);
                                    self.decoded.remove(&i);
                                }
                                egui::ScrollArea::vertical()
                                    .max_height(150.)
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        for msg in history {
                                            ui.monospace(msg);
                                        }
                                    });
                            }
                        }
                        Monitor::Atv {
                            horizontal,
                            vertical,
                            mut fast,
                        } => {
                            let status = |locked| if locked { "locked" } else { "searching" };
                            ui.label(format!(
                                "Horizontal sync {}   Vertical sync {}",
                                status(horizontal),
                                status(vertical)
                            ));
                            if ui.checkbox(&mut fast, "Fast lock").changed() {
                                send(LiveControl::Fast(fast));
                            }
                        }
                        Monitor::Meteor { active, bytes } => {
                            ui.label(format!("Meteor  {:.2} MB", bytes as f64 / 1e6));
                            if x.rig_meteor == Some(i) {
                                ui.label(if active {
                                    "Recording satellite pass"
                                } else {
                                    "Waiting for AOS"
                                });
                                return;
                            }
                            let path = if i == 0 {
                                &mut x.decoder_out
                            } else {
                                &mut x.decoders[i - 1].decoder_out
                            };
                            if active {
                                if ui.button("Stop recording").clicked() {
                                    send(LiveControl::Meteor(None));
                                }
                            } else {
                                field(ui, "New symbol file", path);
                                if ui
                                    .add_enabled(!path.is_empty(), Button::new("Record symbols"))
                                    .clicked()
                                {
                                    send(LiveControl::Meteor(Some(PathBuf::from(&*path))));
                                }
                            }
                        }
                    }
                });
            }
        }
        for (id, text) in &self.decoded {
            if !grouped && only != Some(*id) {
                continue;
            }
            if let Some(display) = self.boards.get_mut(id) {
                if ui.push_id(("tracking", id), |ui| display.compact(ui)).inner {
                    self.full_board = Some(*id);
                }
                if display.board.mapped() {
                    ui.collapsing(format!("Details for decoder {id}"), |ui| ui.label(text));
                } else {
                    ui.label(text);
                }
            } else {
                ui.label(text);
            }
            if let Some(image) = self.preview.get_mut(id) {
                ui.push_id(id, |ui| image.show(ui, *id));
            }
        }
    }
    fn decoder_settings(
        ui: &mut Ui,
        x: &mut crate::options::Options,
        t: &mut crate::engine::Tuning,
        colors: &mut Vec<[u8; 3]>,
    ) {
        let channels = t.vfos.len();
        use crate::decoder::Kind;
        ui.horizontal_wrapped(|ui| {
            for (id, label) in [
                (Kind::Off, "Off"),
                (Kind::Adsb, "ADS-B"),
                (Kind::Uat, "ADS-B UAT"),
                (Kind::Acars, "ACARS"),
                (Kind::MartinM1, "SSTV Martin M1"),
                (Kind::MartinM2, "SSTV Martin M2"),
                (Kind::Ais, "AIS"),
                (Kind::AisDual, "Dual AIS"),
                (Kind::Aprs, "APRS"),
                (Kind::Same, "Weather alerts (SAME)"),
                (Kind::Sstv, "SSTV"),
                (Kind::Vor, "VOR"),
                (Kind::Dab, "DAB/DAB+"),
                (Kind::Hrpt, "NOAA HRPT"),
                (Kind::Falcon9, "Falcon 9 video"),
                (Kind::KgStv, "KG-STV"),
                (Kind::Ryfi, "RyFi"),
                (Kind::Atv, "ATV"),
                (Kind::Meteor, "Meteor"),
                (Kind::Pocsag, "POCSAG"),
                (Kind::M17, "M17"),
            ] {
                if ui.selectable_value(&mut x.decoder, id, label).changed() {
                    x.decoder_out.clear();
                    x.falcon_log.clear();
                    x.falcon_live = false;
                }
            }
        });
        if x.decoder == Kind::Off {
            return;
        }
        ui.add(
            DragValue::new(&mut x.decoder_vfo)
                .range(1..=channels)
                .prefix("VFO "),
        );
        Self::auxiliary(ui, t, colors, &mut x.decoder_vfo);
        match x.decoder {
            Kind::Uat => {
                ui.small("978 MHz downlink. Use 2.4 MS/s and center the VFO.");
            }
            Kind::Acars => {
                ui.small("VHF ACARS. Tune an AM data channel.");
            }
            Kind::MartinM1 | Kind::MartinM2 => {
                ui.small("Martin color SSTV over FM. Save images as PPM.");
            }
            Kind::Adsb => {
                ui.small("1090 MHz. Center the VFO. Use 2 or 2.4 MS/s for ADS-B and Mode S.");
            }
            Kind::AisDual => {
                ui.small("Tune to 161.975 or 162.025 MHz. Both channels must fit in the capture.");
            }
            Kind::Ais => {
                ui.small("161.975 or 162.025 MHz. One AIS channel per VFO.");
            }
            Kind::Aprs => {
                ui.small("1200 baud AFSK. Tune the local APRS frequency.");
            }
            Kind::Same => {
                ui.small("NOAA Weather Radio, NFM. Checks repeated headers. Experimental. Use official sources for warnings.");
            }
            Kind::Sstv => {
                ui.small("Robot 36 over FM. Save images as PPM.");
            }
            Kind::Vor => {
                ui.small("48 kS/s. Bearing and quality estimates for experimentation only.");
            }
            Kind::Dab => {
                ui.small("Mode I at 2.048 MS/s. Service labels and CRC-checked FIBs.");
                if !cfg!(target_os = "android") {
                    ui.checkbox(&mut x.dab_audio, "Play with sdr-rs-dab");
                    if x.dab_audio {
                        ui.label("Service label (blank for first audio service)");
                        ui.text_edit_singleline(&mut x.dab_service);
                    }
                }
            }
            Kind::Hrpt => {
                ui.small("3 MS/s. NOAA AVHRR channels 1–5, RGB 221 preview and five-channel 10-bit words (big endian).");
            }
            Kind::KgStv => {
                ui.small(
                    "1,200 Bd headers. Decode a USB-mode audio WAV in Satellite and KG-STV images.",
                );
            }
            Kind::Ryfi => {
                ui.small("1 MS/s. Packets with a two-byte length prefix.");
            }
            Kind::Falcon9 => {
                ui.small("6 MS/s. Save the MPEG transport stream as .ts.");
                #[cfg(not(target_os = "android"))]
                ui.checkbox(&mut x.falcon_live, "Play live video with ffplay");
                field(ui, "New GPS log (optional)", &mut x.falcon_log);
            }
            Kind::Atv => {
                ui.checkbox(&mut x.ntsc, "NTSC timing (default PAL)");
                ui.checkbox(&mut x.atv_interlace, "Weave fields at 768 pixels per line");
                ui.add(Slider::new(&mut x.atv_level, 0.01..=0.8).text("Sync threshold"));
                ui.add(Slider::new(&mut x.atv_horizontal, 0.0..=0.2).text("Line start"));
                ui.add(Slider::new(&mut x.atv_vertical, 0..=64).text("Skip lines"));
                ui.checkbox(&mut x.atv_invert, "Invert modulation");
                ui.checkbox(&mut x.atv_scope, "Show sync waveform");
                ui.small("AM video carrier, grayscale PGM fields");
            }
            Kind::Meteor => {
                ui.horizontal(|ui| {
                    for rate in [72000, 80000] {
                        ui.selectable_value(&mut x.meteor_baud, rate, format!("{rate} Bd"));
                    }
                });
                ui.checkbox(&mut x.oqpsk, "OQPSK");
                ui.checkbox(&mut x.meteor_broken, "Broken modulation recovery");
                ui.checkbox(&mut x.meteor_conjugate, "Invert Q");
                ui.horizontal(|ui| {
                    for n in 0..4 {
                        ui.selectable_value(&mut x.meteor_turns, n, format!("{}°", 90 * n as u16));
                    }
                });
                ui.add(
                    DragValue::new(&mut x.meteor_offset)
                        .prefix("Carrier offset ")
                        .range(-144000..=144000)
                        .suffix(" Hz"),
                );
                ui.small("Signed soft symbols for LRPT decoding");
            }
            Kind::Pocsag => {
                ui.horizontal(|ui| {
                    for rate in [512, 1200, 2400] {
                        ui.selectable_value(&mut x.pager_baud, rate, format!("{rate} Bd"));
                    }
                });
            }
            Kind::M17 => {
                ui.small("Clear Codec2 3200 voice replaces this VFO’s audio.");
                return;
            }
            Kind::Off => return,
        }
        field(ui, "New output file (optional)", &mut x.decoder_out);
    }
    fn plugin_controls(&mut self, ui: &mut Ui, only: Option<(usize, String)>) {
        if let Some(session) = &self.session {
            for panel in &mut self.panels {
                if let Some((slot, name)) = &only
                    && (panel.index != *slot || panel.name != *name)
                {
                    continue;
                }
                ui.collapsing(format!("{}  {}", panel.index, panel.name), |ui| {
                    for (n, p) in panel.params.iter_mut().enumerate() {
                        let label = p.name().to_owned();
                        let prev = p.value;
                        ui.push_id(n, |ui| {
                            if p.toggle == 5 {
                                let name = label.split('|').next().unwrap_or_default();
                                let mut selected = p.value as usize;
                                egui::ComboBox::from_label(name)
                                    .selected_text(p.choices().nth(selected).unwrap_or_default())
                                    .show_ui(ui, |ui| {
                                        for (j, text) in p.choices().enumerate() {
                                            ui.selectable_value(&mut selected, j, text);
                                        }
                                    });
                                p.value = selected as f32;
                            } else if p.toggle == 6 {
                                ui.separator();
                                ui.strong(label);
                            } else if p.toggle == 7 {
                                ui.label(label);
                                let text = panel.text.entry(n).or_default();
                                ui.add(egui::TextEdit::singleline(text).char_limit(256));
                                if ui.button("Apply text").clicked() {
                                    let _ = session.commands.send(Control::TextParameter(
                                        panel.index,
                                        n,
                                        text.clone(),
                                    ));
                                }
                            } else if p.toggle == 4 {
                                p.value = if ui.button(label).clicked() { 1. } else { 0. };
                            } else if matches!(p.toggle, 2 | 3) {
                                let mut input = eframe::egui::DragValue::new(&mut p.value)
                                    .range(p.min..=p.max)
                                    .prefix(format!("{label} "));
                                if p.toggle == 2 {
                                    input = input.max_decimals(0);
                                } else {
                                    input = input.speed(0.01);
                                }
                                ui.add(input);
                                if p.toggle == 2 {
                                    p.value = p.value.round();
                                }
                            } else if p.toggle == 1 {
                                let mut on = p.value != 0.;
                                if ui.checkbox(&mut on, label).changed() {
                                    p.value = if on { 1. } else { 0. };
                                }
                            } else {
                                ui.add(Slider::new(&mut p.value, p.min..=p.max).text(label));
                            }
                        });
                        if (p.toggle == 4 && p.value == 1.) || (p.toggle != 4 && p.value != prev) {
                            let _ =
                                session
                                    .commands
                                    .send(Control::Parameter(panel.index, n, p.value));
                            if p.toggle == 4 {
                                p.value = 0.;
                            }
                        }
                    }
                });
            }
        }
    }
    fn setup_controls(&mut self, ui: &mut Ui) {
        self.portable_ui(ui);
        self.plugin_controls(ui, None);
        ui.collapsing("Menu order", |ui| {
            ui.checkbox(&mut self.prefs.lock_menu, "Lock menu order");
            if self.prefs.lock_menu {
                return;
            }
            let instances = if self.prefs.separate_panels {
                self.instances_layout()
            } else {
                vec![]
            };
            let mut panels = self.panel_sequence(&instances);
            for (i, id) in panels.clone().into_iter().enumerate() {
                ui.push_id(id, |ui| {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(i > 0, Button::new("Up")).clicked() {
                            panels.swap(i, i - 1);
                        }
                        if ui
                            .add_enabled(i + 1 < panels.len(), Button::new("Down"))
                            .clicked()
                        {
                            panels.swap(i, i + 1);
                        }
                        ui.label(if id < LABELS.len() {
                            LABELS[id]
                        } else {
                            &instances[id - LABELS.len()].1
                        });
                    })
                });
            }
            self.save_panel_order(&panels, &instances);
        });
        ui.add_enabled_ui(self.session.is_none() && !self.waiting_usb(), |ui| {
            self.setup_stopped(ui)
        });
        if !cfg!(target_os = "android") {
            for (id, values) in &self.plots {
                ui.label(format!("Plugin {} plot", id + 1));
                symbol_plot(ui, values);
            }
            ui.strong("Plugin instances");
            self.prefs.instances.show(ui, &mut self.note);
            ui.strong("Plugin library");
            ui.add_enabled(
                self.session.is_none(),
                egui::Checkbox::new(&mut self.prefs.separate_companion, "Separate SDR++ window"),
            );
            field(ui, "Absolute library path", &mut self.plugin_path);
            picker::browse(ui, &mut self.plugin_path, false);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Install SDR++ module").clicked() {
                    self.note = match crate::native::host::install_module(std::path::Path::new(
                        &self.plugin_path,
                    )) {
                        Ok(name) => {
                            format!("Installed {name}. Select Find SDR++ modules to refresh.")
                        }
                        Err(e) => format!("Cannot install SDR++ module. {e:#}"),
                    };
                }
                if ui.button("Install Rust plugin").clicked() {
                    match crate::plugins::install(
                        std::path::Path::new(&self.plugin_path),
                        &self.dir,
                    ) {
                        Ok(p) => self.plugin_path = p.to_string_lossy().into_owned(),
                        Err(e) => self.note = e.to_string(),
                    }
                }
                if ui
                    .add_enabled(
                        !self.plugin_path.is_empty() && self.prefs.instances.can_add(),
                        Button::new("Add instance"),
                    )
                    .clicked()
                {
                    self.prefs.instances.add(self.plugin_path.clone());
                }
            });
            field(
                ui,
                "SDR++ returns (iq, audio=Voice, audio2=Weather)",
                &mut self.prefs.settings.extra.sdrpp_return,
            );
            let mode = &self.prefs.settings.extra.sdrpp_return;
            let channels = self.prefs.settings.tuning.vfos.len();
            self.prefs.instances.inspect(ui, mode, channels);
            if self.session.is_some() {
                if self.companion_config.1 != *mode {
                    match crate::native::bridge::impact(&self.companion_config.1, mode, channels) {
                        Ok(msg) => {
                            ui.small(msg);
                        }
                        Err(e) => {
                            ui.label(e.to_string());
                        }
                    }
                }
                ui.small("I/Q input changes take effect on the next Start.");
                if ui
                    .add_enabled(
                        self.prefs.instances.ready(),
                        Button::new("Apply plugin changes"),
                    )
                    .clicked()
                {
                    let mut x = crate::options::Options::default();
                    self.prefs.instances.apply(&mut x);
                    let mut view_port = None;
                    let next = (
                        x.sdrpp_plugins.clone(),
                        self.prefs.settings.extra.sdrpp_return.clone(),
                    );
                    let restart = self.companion_config.0.is_empty() != next.0.is_empty();
                    self.companion_config = next;
                    if restart && x.sdrpp_plugins.is_empty() {
                        self.view = None;
                    }
                    if restart
                        && !self.prefs.separate_companion
                        && !x.sdrpp_plugins.is_empty()
                        && crate::native::host::panel_path().is_some()
                    {
                        match module_view::View::listen() {
                            Ok((view, port)) => {
                                self.view = Some(view);
                                view_port = Some(port);
                            }
                            Err(e) => {
                                self.note = e.to_string();
                                return;
                            }
                        }
                    }
                    self.send(Control::Plugins {
                        dsp: x.plugins,
                        modules: x.sdrpp_plugins,
                        view_port,
                        return_mode: self.prefs.settings.extra.sdrpp_return.clone(),
                    });
                }
            }
        }
    }
    fn setup_stopped(&mut self, ui: &mut Ui) {
        let x = &mut self.prefs.settings.extra;
        ui.add(
            DragValue::new(&mut x.converter)
                .prefix("Converter ")
                .suffix(" Hz"),
        );
        field(ui, "Preset name", &mut self.converter_name);
        if ui.button("Save offset").clicked() && !self.converter_name.trim().is_empty() {
            self.prefs
                .converters
                .insert(self.converter_name.clone(), x.converter);
        }
        self.prefs.converters.retain(|key, v| {
            ui.horizontal(|ui| {
                if ui.button(key).clicked() {
                    x.converter = *v;
                }
                !ui.small_button("Remove").clicked()
            })
            .inner
        });
        if !cfg!(target_os = "android") {
            #[cfg(feature = "audio")]
            {
                ui.checkbox(&mut x.portaudio, "PortAudio");
                if x.portaudio {
                    ui.add(
                        DragValue::new(&mut x.portaudio_rate)
                            .range(8000..=192000)
                            .suffix(" Hz playback"),
                    );
                    if ui.button("List audio outputs").clicked() {
                        match crate::native::playback::Port::devices() {
                            Ok(v) => self.pa_devices = v,
                            Err(e) => self.note = format!("{e:#}"),
                        }
                    }
                    ui.selectable_value(&mut x.portaudio_device, None, "Default device");
                    for (id, name) in &self.pa_devices {
                        ui.selectable_value(
                            &mut x.portaudio_device,
                            Some(*id),
                            format!("{id} · {name}"),
                        );
                    }
                }
            }
            field(ui, "Discord application ID", &mut x.discord_id);
            ui.small("Shares mode and channel count with Discord. Clear to disable.");
            ui.separator();
        }
        ui.separator();
        let old_path = self.profile_path.clone();
        field(ui, "SDR++ settings folder", &mut self.profile_path);
        picker::browse(ui, &mut self.profile_path, true);
        if old_path != self.profile_path {
            self.profile_preview = None;
        }

        if ui.button("Preview profile").clicked() {
            self.profile_preview = None;
            match profile::load(std::path::Path::new(&self.profile_path)) {
                Ok(p) => self.profile_preview = Some(Box::new(p)),
                Err(e) => self.note = format!("Cannot import profile. {e:#}"),
            }
        }
        if let Some(p) = &self.profile_preview {
            ui.label(profile::summary(&self.prefs, p));
            if ui.button("Apply profile").clicked() {
                let mut p = *self.profile_preview.take().unwrap();
                if cfg!(target_os = "android") {
                    p.record_dir = self.dir.to_string_lossy().into_owned();
                }
                self.prefs
                    .receivers
                    .remember(&self.prefs.settings.source, &self.devices);
                p.receivers = self.prefs.receivers.clone();
                p.instances = self.prefs.instances.clone();
                for (key, rate) in &self.prefs.settings.extra.speaker_rates {
                    p.settings
                        .extra
                        .speaker_rates
                        .entry(key.clone())
                        .or_insert(*rate);
                }
                self.profile_undo =
                    Some((Box::new(std::mem::replace(&mut self.prefs, p)), self.active));
                self.restore_profile(ui.ctx(), 0);
                self.note = "Profile imported. Check the source before Start.".into();
            } else if ui.button("Cancel import").clicked() {
                self.profile_preview = None;
            }
        }
        if self.profile_undo.is_some()
            && ui.button("Undo profile import").clicked()
            && let Some((old, index)) = self.profile_undo.take()
        {
            self.prefs = *old;
            self.profile_preview = None;
            self.restore_profile(ui.ctx(), index);
            self.note = "Previous profile restored.".into();
        }
    }
    fn restore_profile(&mut self, ctx: &egui::Context, index: usize) {
        self.show_controls = self.prefs.show_menu;
        self.layout_epoch = self.layout_epoch.wrapping_add(1);
        self.confirm_bias = false;
        self.idle_rig = None;
        self.active = index.min(self.prefs.settings.tuning.vfos.len().saturating_sub(1));
        self.scan = None;
        self.scope = Default::default();
        self.primary_draft = None;
        self.stream_drafts.clear();
        sync_colors(
            &mut self.prefs.colors,
            self.prefs.settings.tuning.vfos.len(),
        );
        self.prefs.plan = self.prefs.plan.min(self.plans.len().saturating_sub(1));
        self.prefs.palette = self
            .prefs
            .palette
            .min(self.palettes.len().saturating_sub(1));
        ctx.set_zoom_factor(self.prefs.scale);
        style(ctx, self.prefs.theme, &self.themes);
        self.store();
    }
}

fn parse_dial(s: &str) -> Option<u64> {
    let lower = s.trim().to_ascii_lowercase().replace([' ', '_'], "");
    let (num, factor) = [("ghz", 1e9), ("mhz", 1e6), ("khz", 1e3), ("hz", 1.)]
        .into_iter()
        .find_map(|(suffix, f)| lower.strip_suffix(suffix).map(|n| (n, f)))
        .unwrap_or((&lower, 1.));
    let normalized;
    let num = if let Some((whole, tail)) = num.split_once(',') {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(whole) {
            return None;
        }
        normalized = if !tail.contains(',') && factor > 1. && digits(tail) {
            format!("{whole}.{tail}")
        } else if whole.len() <= 3 && tail.split(',').all(|g| g.len() == 3 && digits(g)) {
            num.replace(',', "")
        } else {
            return None;
        };
        &normalized
    } else {
        num
    };
    let value = num.parse::<f64>().ok()? * factor;
    (0.0..=100_000_000_000.0)
        .contains(&value)
        .then(|| value.round() as u64)
}
fn type_digit(hz: u64, n: u32, digit: u8) -> u64 {
    let unit = 10u64.pow(n);
    (hz - hz / unit % 10 * unit)
        .saturating_add(u64::from(digit) * unit)
        .min(100_000_000_000)
}
fn digit_control(ui: &mut Ui, hz: &mut u64) -> bool {
    let old = *hz;
    let id = ui.make_persistent_id("dial_cursor");
    let mut cursor = ui.data(|d| d.get_temp::<u32>(id)).unwrap_or(5);
    let focus = ui.memory(|m| m.has_focus(id));
    let mut hovered = None;
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.;
        for n in (0..12).rev() {
            if n % 3 == 2 && n < 11 {
                ui.add_space(4.);
            }
            let unit = 10u64.pow(n);
            let digit = (old / unit) % 10;
            let hit = ui
                .add_sized(
                    [14., 28.],
                    Button::new(RichText::new(digit.to_string()).monospace())
                        .selected(focus && cursor == n)
                        .frame(true),
                )
                .on_hover_text("Click above or below the middle, or scroll to tune");
            if hit.hovered() {
                hovered = Some(n);
            }
            if hit.clicked() || hit.secondary_clicked() {
                cursor = n;
                ui.memory_mut(|m| m.request_focus(id));
            }
            if hit.secondary_clicked() {
                *hz = old / (unit * 10) * (unit * 10);
            } else if hit.hovered() || hit.clicked() {
                let wheel = ui.input(|i| i.raw_scroll_delta.y);
                let up = if hit.clicked() {
                    hit.interact_pointer_pos()
                        .is_some_and(|p| p.y < hit.rect.center().y)
                } else if wheel != 0. {
                    wheel > 0.
                } else {
                    continue;
                };
                *hz = if up {
                    old.saturating_add(unit).min(100_000_000_000)
                } else {
                    old.saturating_sub(unit)
                };
            }
        }
        ui.label("Hz");
    });
    ui.interact(
        row.response.rect,
        id,
        egui::Sense::focusable_noninteractive(),
    );
    if focus || hovered.is_some() && !ui.ctx().wants_keyboard_input() {
        if !focus && let Some(n) = hovered {
            cursor = n;
        }
        for event in ui.input(|i| i.events.clone()) {
            match event {
                egui::Event::Copy => ui.ctx().copy_text(format!("{} Hz", *hz)),
                egui::Event::Paste(s) => {
                    if let Some(n) = parse_dial(&s) {
                        *hz = n;
                    }
                }
                egui::Event::Text(text) => {
                    for d in text.bytes().filter(u8::is_ascii_digit) {
                        *hz = type_digit(*hz, cursor, d - b'0');
                        cursor = cursor.saturating_sub(1);
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                }
                egui::Event::Key {
                    key, pressed: true, ..
                } => {
                    use egui::Key::*;
                    let unit = 10u64.pow(cursor);
                    match key {
                        ArrowLeft | Backspace => cursor = (cursor + 1).min(11),
                        ArrowRight => cursor = cursor.saturating_sub(1),
                        ArrowUp => *hz = hz.saturating_add(unit).min(100_000_000_000),
                        ArrowDown => *hz = hz.saturating_sub(unit),
                        Delete | Enter => *hz = *hz / (unit * 10) * (unit * 10),
                        Escape => ui.memory_mut(|m| m.surrender_focus(id)),
                        _ => continue,
                    }
                    if !matches!(key, Enter | Escape) {
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                }
                _ => {}
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(id, cursor));
    *hz != old
}
#[test]
fn keyboard_tuning() {
    assert_eq!(parse_dial("99.9 MHz"), Some(99900000));
    assert_eq!(parse_dial("99,9 MHz"), Some(99900000));
    assert_eq!(parse_dial("99,900 MHz"), Some(99900000));
    assert_eq!(parse_dial("99,9"), None);
    assert_eq!(parse_dial("99,9,9 MHz"), None);
    assert_eq!(parse_dial("99,9.2 MHz"), None);
    assert_eq!(parse_dial("99,900 Hz"), Some(99900));
    assert_eq!(parse_dial("99,900,000 Hz"), Some(99900000));
    assert_eq!(parse_dial("99 900 kHz"), Some(99900000));
    assert_eq!(parse_dial("-1"), None);
    assert_eq!(parse_dial("NaN"), None);
    assert_eq!(type_digit(99900000, 5, 1), 99100000);
}

fn hardware_controls(ui: &mut Ui, src: &mut crate::source::SourceConfig) {
    let h = &mut src.hardware;
    let key = src.address.as_str();
    if matches!(key, "limesdr" | "bladerf" | "usrp") {
        if key == "usrp" && !h.uhd_slot.is_empty() {
            field(ui, "UHD slot (clear for numeric channel)", &mut h.uhd_slot);
        }
        if h.uhd_slot.is_empty() {
            ui.add(
                DragValue::new(&mut h.channel)
                    .range(0..=if key == "usrp" { 31 } else { 1 })
                    .prefix("RX channel "),
            );
        }
    }
    if key == "limesdr" && ui.checkbox(&mut h.lime_db, "Use gain in dB").changed() {
        src.gain = None;
    }
    if key == "spectran-rtsa" || key == "sddc" {
        ui.add(DragValue::new(&mut src.device).prefix("Device "));
        if key == "sddc" {
            field(ui, "SDDC serial (optional)", &mut h.serial);
            ui.small("Install firmware with tools/adapters.py or set SDR_RS_SDDC_FIRMWARE. Use 4, 8, 16, 32 or 64 MS/s.");
        } else {
            rtsa_controls(ui, h, &mut src.gain);
        }
    }
    if key == "harogic" {
        ui.horizontal_wrapped(|ui| {
            ui.label("RX port");
            ui.selectable_value(&mut h.htra_port, None, "Default");
            for (id, text) in ["External", "Internal", "ANT", "T/R", "SWR", "INT"]
                .into_iter()
                .enumerate()
            {
                ui.selectable_value(&mut h.htra_port, Some(id as u8), text);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("LO mode");
            ui.selectable_value(&mut h.htra_lo, None, "Default");
            for (id, text) in ["Auto", "Speed", "Spurs", "Phase noise"]
                .into_iter()
                .enumerate()
            {
                ui.selectable_value(&mut h.htra_lo, Some(id as u8), text);
            }
        });
        for (label, v, on) in [
            ("Preamp", &mut h.htra_preamp, "Auto"),
            ("IF AGC", &mut h.htra_if_agc, "On"),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.label(label);
                ui.selectable_value(v, None, "Default");
                ui.selectable_value(v, Some(true), on);
                ui.selectable_value(v, Some(false), "Off");
            });
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut h.high_linearity, false, "Low noise");
            ui.selectable_value(&mut h.high_linearity, true, "High linearity");
        });
    }
    if key == "rfnm" {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut h.rf_path, None, "Default path");
            for (id, name) in [
                "SMA A", "SMA B", "SMA C", "SMA D", "SMA E", "SMA F", "SMA G", "SMA H", "Embedded",
            ]
            .into_iter()
            .enumerate()
            {
                ui.selectable_value(&mut h.rf_path, Some(id as u8), name);
            }
        });
    }
    if key == "fobossdr" {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut h.antenna, None, "RF");
            ui.selectable_value(&mut h.antenna, Some(1), "HF1");
            ui.selectable_value(&mut h.antenna, Some(2), "HF2");
        });
    }
    if key == "limesdr" {
        let mut manual = h.antenna.is_some();
        if ui.checkbox(&mut manual, "Select Lime antenna").changed() {
            h.antenna = manual.then_some(1);
        }
        if let Some(id) = &mut h.antenna {
            ui.add(DragValue::new(id).range(0..=15).prefix("Antenna port "));
        }
    }
    if key == "sdrplay" {
        ui.horizontal(|ui| {
            ui.label("RSPduo tuner");
            ui.selectable_value(&mut h.channel, 0, "A");
            if ui.selectable_value(&mut h.channel, 1, "B").clicked() {
                h.high_z = false;
            }
        });
    }
    if key == "usrp" {
        field(
            ui,
            "UHD clock (internal, external, gpsdo or blank)",
            &mut h.uhd_clock,
        );
        field(ui, "RX antenna", &mut h.rx_antenna);
    }
    if matches!(key, "bladerf" | "fobossdr") {
        use crate::source::ClockSource::*;
        ui.horizontal_wrapped(|ui| {
            ui.label("Clock");
            ui.selectable_value(&mut h.clock_source, None, "Default");
            ui.selectable_value(&mut h.clock_source, Some(Onboard), "Onboard");
            ui.selectable_value(&mut h.clock_source, Some(External), "External");
        });
    }
    if key == "sdrplay" {
        let old = h.if_mode;
        if old == 0 {
            ComboBox::from_label("Bandwidth")
                .selected_text(
                    h.rf_filter
                        .map_or_else(|| "Auto".into(), |v| format!("{} kHz", v / 1000)),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut h.rf_filter, None, "Auto");
                    for bw in crate::source::RSP_BW {
                        ui.selectable_value(
                            &mut h.rf_filter,
                            Some(bw),
                            format!("{} kHz", bw / 1000),
                        );
                    }
                });
        }
        let label = |n: u8| {
            if n == 0 {
                "Zero IF".to_owned()
            } else {
                let (freq, bw, _, _) = crate::source::LOW_IF[usize::from(n - 1)];
                format!("IF {freq} kHz, BW {bw} kHz")
            }
        };
        ComboBox::from_id_salt("rsp-if")
            .selected_text(label(old.min(6)))
            .show_ui(ui, |ui| {
                for n in 0..=6 {
                    ui.selectable_value(&mut h.if_mode, n, label(n));
                }
            });
        if let Some((_, _, _, rate)) = h.low_if() {
            src.rate = rate;
            ui.label(format!("{rate} S/s"));
        } else if old != 0 {
            src.rate = 2000000;
        }
    }

    if matches!(key, "rfspace" | "hermes" | "spectran" | "pluto-ip") {
        if key == "pluto-ip" {
            ui.small("IIOD default 192.168.2.1:30431");
        }
        field(ui, "Receiver host:port", &mut h.endpoint);
    }
    if matches!(key, "kcsdr" | "bladerf" | "usrp" | "limesdr")
        || (!cfg!(target_os = "android")
            && matches!(key, "airspy" | "airspyhf" | "hydrasdr" | "hackrf"))
    {
        field(ui, "Serial (empty for first)", &mut h.serial);
    }
    if matches!(key, "dlcr" | "rfnm") {
        field(ui, "Serial", &mut h.serial);
        ui.add(
            DragValue::new(&mut h.channel)
                .prefix("Channel ")
                .range(0..=7),
        );
    }
    if matches!(key, "perseus" | "rtlsdr" | "fobossdr") {
        ui.add(DragValue::new(&mut src.device).prefix("Device "));
    }
    if matches!(key, "sdrplay" | "harogic") {
        ui.add(DragValue::new(&mut src.device).prefix("Device "));
    }
    if matches!(
        key,
        "hackrf" | "pluto-ip" | "plutosdr" | "usrp" | "bladerf" | "limesdr"
    ) {
        if let Some(index) = h.filter_preset {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("SDR++ bandwidth preset {index}"));
                if ui.button("Clear preset").clicked() {
                    h.filter_preset = None;
                }
            });
        }
        let mut manual = h.rf_filter.is_some();
        if ui.checkbox(&mut manual, "Baseband filter").changed() {
            h.rf_filter = manual.then_some(1750000);
            h.filter_preset = None;
        }
        if let Some(bw) = &mut h.rf_filter {
            ui.add(DragValue::new(bw).range(1..=u32::MAX).suffix(" Hz"));
        }
    }
}

fn rtsa_controls(ui: &mut Ui, h: &mut crate::source::Hardware, gain: &mut Option<f32>) {
    for (title, selection, options) in [
        (
            "USB compression",
            &mut h.rtsa_compression,
            ["Auto", "Raw", "Compressed"],
        ),
        ("Gain control", &mut h.rtsa_agc, ["Manual", "Peak", "Power"]),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(title);
            for (i, text) in options.iter().enumerate() {
                ui.selectable_value(selection, i as u8, *text);
            }
        });
    }
    ui.checkbox(&mut h.amp, "Amplifier");
    ui.checkbox(&mut h.rtsa_preamp, "Preamp");
    ui.add_enabled(
        h.rtsa_agc == 0,
        DragValue::new(gain.get_or_insert(-20.))
            .range(-100.0..=20.)
            .suffix(" dBm"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, RawInput};

    #[test]
    fn dial_keeps_keyboard_focus_between_frames() {
        let ctx = egui::Context::default();
        let mut hz = 0;
        let mut frame = |init, events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let id = ui.make_persistent_id("dial_cursor");
                        if init {
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                        digit_control(ui, &mut hz);
                    });
                },
            );
            hz
        };
        frame(true, vec![]);
        frame(false, vec![]);
        assert_eq!(
            frame(false, vec![Event::Paste("99.9 MHz".into())]),
            99_900_000
        );
        assert_eq!(frame(false, vec![Event::Text("12".into())]), 99_120_000);
        frame(false, vec![]);
        assert_eq!(frame(false, vec![Event::Text("3".into())]), 99_123_000);
    }

    #[test]
    fn editing_sample_rate_preserves_the_pixel_station() {
        let ctx = egui::Context::default();
        let mut rate = 1_024_000;
        let mut offset = 245_000;
        let mut frame = |events, decimate: u32| {
            let mut pos = egui::Pos2::ZERO;
            let input = RawInput {
                events,
                ..Default::default()
            };
            let effective = rate / decimate;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    pos = rate_control(ui, &mut rate).rect.center();
                    offset_control(ui, &mut offset, 1000, effective);
                });
            });
            assert_eq!(99_655_000 + offset, 99_900_000);
            (rate, pos)
        };
        let click = |pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            vec![Event::PointerMoved(pos), button(true), button(false)]
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let (_, pos) = frame(vec![], 1);
        frame(click(pos), 1);
        frame(vec![], 1);
        for digit in "2048000".chars() {
            assert_eq!(frame(vec![Event::Text(digit.to_string())], 1).0, 1_024_000);
        }
        assert_eq!(frame(vec![key(Key::Enter)], 1).0, 2_048_000);
        frame(vec![], 2);
        // At 8× the station is temporarily outside the capture.
        let (_, pos) = frame(vec![], 8);
        frame(click(pos), 2);
        frame(vec![], 2);
        frame(vec![Event::Text("80".into())], 2);
        frame(vec![key(Key::Escape)], 2);
        assert_eq!(frame(vec![], 2).0, 2_048_000);
    }
}

fn symbol_plot(ui: &mut Ui, points: &[f32]) {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width().max(90.), 82.),
        egui::Sense::hover(),
    );
    let paint = ui.painter_at(rect);
    let y = |v: f32| rect.center().y - v.clamp(-1., 1.) * 36.;
    for v in [-0.8, 0., 0.8] {
        paint.hline(
            rect.x_range(),
            y(v),
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    }
    for (i, &v) in points.iter().enumerate() {
        paint.circle_filled(
            egui::pos2(
                rect.left() + 2. + i as f32 * (rect.width() - 4.) / points.len().max(1) as f32,
                y(v),
            ),
            1.4,
            ink(ui, MINT),
        );
    }
}

#[test]
fn heading_reorder_moves_only_the_dragged_panel() {
    let mut order = vec![0, 1, 2, 3];
    move_panel(&mut order, 1, 3, true);
    assert_eq!(order, [0, 2, 3, 1]);
    move_panel(&mut order, 3, 0, false);
    move_panel(&mut order, 2, 2, true);
    assert_eq!(order, [3, 0, 2, 1]);
}

#[test]
fn removing_a_panel_preserves_survivors_across_reload() {
    for (kind, start) in [("radio", 0), ("recorder", 1)] {
        let mut p = Preferences::default();
        let first = format!("{kind}{start}");
        let next = format!("{kind}{}", start + 1);
        let last = format!("{kind}{}", start + 2);
        p.instance_order = vec![
            next.clone(),
            "recorder0".into(),
            first.clone(),
            last.clone(),
        ];
        for (key, v) in [
            (first.clone(), false),
            (next.clone(), true),
            (last.clone(), false),
            ("recorder0".into(), true),
        ] {
            p.instance_open.insert(key, v);
        }
        let mut epoch = 0;
        forget_panel(
            &mut p.instance_order,
            &mut p.instance_open,
            &mut epoch,
            kind,
            start,
        );
        let p: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(
            p.instance_order,
            [first.clone(), "recorder0".into(), next.clone()]
        );
        assert!(p.instance_open[&first] && !p.instance_open[&next] && p.instance_open["recorder0"]);
        assert!(!p.instance_open.contains_key(&last));
        assert_eq!(epoch, 1);
    }
}
