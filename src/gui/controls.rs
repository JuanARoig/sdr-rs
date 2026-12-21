use super::*;
use egui::{Button, CollapsingHeader, ComboBox, DragValue, Slider, TextEdit, Ui};
use std::time::{SystemTime, UNIX_EPOCH};

fn heading(title: &str) -> CollapsingHeader {
    CollapsingHeader::new(RichText::new(title).strong().size(15.)).default_open(true)
}
fn field(ui: &mut Ui, label: &str, text: &mut String) {
    ui.label(label);
    ui.add(TextEdit::singleline(text).desired_width(ui.available_width()));
}
impl Radio {
    pub fn header(&mut self, ui: &mut Ui, compact: bool) {
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if !compact {
                ui.label(RichText::new("sdr-rs").strong().size(22.).color(MINT));
                ui.add_space(14.);
            }
            ui.toggle_value(&mut self.show_controls, "Controls");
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
            if ui.add_enabled(!self.stopping, button).clicked() {
                if live {
                    self.stop();
                } else {
                    self.start();
                }
            }
            let s = &mut self.prefs.settings;
            let t = &mut s.tuning;
            for i in 0..t.vfos.len() {
                ui.selectable_value(
                    &mut self.active,
                    i,
                    RichText::new(format!("VFO {}", i + 1)).color(color(i)),
                );
            }
            if t.vfos.len() < MAX_VFOS && ui.button("+").on_hover_text("Add a receiver").clicked() {
                self.active = t.vfos.len();
                t.vfos.push(Vfo {
                    offset: (self.rate as i32 / 8).min(60000),
                    ..Default::default()
                });
            }
            if t.vfos.len() > 1
                && ui
                    .button("−")
                    .on_hover_text("Remove selected receiver")
                    .clicked()
            {
                t.vfos.remove(self.active);
                self.active = self.active.saturating_sub(1);
            }
            let c = color(self.active);
            let mut hz = t
                .center
                .saturating_add_signed(t.vfos[self.active].offset as i64);
            ui.scope(|ui| {
                ui.style_mut().override_text_style = Some(egui::TextStyle::Heading);
                ui.visuals_mut().override_text_color = Some(c);
                if ui
                    .add(
                        DragValue::new(&mut hz)
                            .speed(self.prefs.step)
                            .custom_formatter(|v, _| {
                                let hz = v as u64;
                                format!(
                                    "{} {:03} {:03}",
                                    hz / 1000000,
                                    (hz / 1000) % 1000,
                                    hz % 1000
                                )
                            })
                            .custom_parser(|v| v.replace([' ', ','], "").parse().ok())
                            .range(0..=100000000000u64)
                            .suffix(" Hz"),
                    )
                    .on_hover_text("Drag to tune or click to enter Hz")
                    .changed()
                {
                    select_frequency(
                        t,
                        self.active,
                        hz,
                        self.rate,
                        !live || tunable(s.source.kind),
                    );
                }
            });
            let v = &mut t.vfos[self.active];
            ui.toggle_value(&mut v.muted, "Mute");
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
        ui.horizontal_wrapped(|ui| {
            let v = &mut self.prefs.settings.tuning.vfos[self.active];
            for mode in Mode::ALL {
                if ui
                    .selectable_label(v.mode == mode, format!("{mode:?}"))
                    .clicked()
                {
                    v.set_mode(mode);
                }
            }
            ui.separator();
            ui.label("Step");
            ui.add(
                DragValue::new(&mut self.prefs.step)
                    .range(1..=1000000)
                    .suffix(" Hz"),
            );
            ui.label("Zoom");
            ui.add(
                Slider::new(&mut self.prefs.zoom, 1.0..=128.)
                    .logarithmic(true)
                    .suffix("×"),
            );
            if ui.button("Fit").clicked() {
                self.prefs.zoom = 1.;
            }
        });
        ui.add_space(5.);
    }
    pub fn controls(&mut self, ui: &mut Ui) {
        ui.add_space(5.);
        heading("Source").show(ui, |ui| self.source_controls(ui));
        ui.separator();
        heading("Channel").show(ui, |ui| self.channel_controls(ui));
        ui.separator();
        heading("Recorder").show(ui, |ui| self.record_controls(ui));
        ui.separator();
        ui.collapsing("Frequency manager", |ui| self.bookmarks(ui));
        ui.collapsing("Spectrum and waterfall", |ui| self.display_controls(ui));
        ui.collapsing("Network outputs", |ui| {
            ui.add_enabled_ui(self.session.is_none(), |ui| {
                let s = &mut self.prefs.settings;
                field(ui, "Audio destination · UDP PCM16", &mut s.udp_audio);
                field(ui, "I/Q destination · UDP CF32", &mut s.udp_iq);
                field(ui, "Rigctl bind address", &mut s.rigctl);
                ui.small("Use host:port. Leave empty to disable.");
            });
        });
        if ui.button("Save settings").clicked() {
            self.note = "Settings saved".into();
            self.store();
        }
        ui.add_space(14.);
    }
    fn source_controls(&mut self, ui: &mut Ui) {
        let live = self.session.is_some() || self.waiting_usb();
        let s = &mut self.prefs.settings;
        let src = &mut s.source;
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
                        #[cfg(feature = "soapy")]
                        (Input::Soapy, "SoapySDR"),
                        #[cfg(all(feature = "audio", not(target_os = "android")))]
                        (Input::Soundcard, "Soundcard · stereo I/Q"),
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
                src.address = match src.kind {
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
                    field(ui, "File path or drop file", &mut src.address);
                    ui.checkbox(&mut src.repeat, "Loop playback");
                }
                Input::Rtl => {
                    #[cfg(target_os = "android")]
                    ui.small("Connect the RTL-SDR over USB. Press Start and allow access.");
                    ui.horizontal(|ui| {
                        ui.label("Device");
                        ui.add(DragValue::new(&mut src.device));
                    });
                }
                Input::Soapy => field(ui, "Device arguments", &mut src.address),
                Input::Soundcard => {}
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
            if matches!(src.kind, Input::Tcp | Input::Udp | Input::Raw) {
                ui.horizontal(|ui| {
                    for fmt in [Format::Cu8, Format::Cs8, Format::Cs16, Format::Cf32] {
                        ui.selectable_value(&mut src.format, fmt, format!("{fmt:?}"));
                    }
                });
            }
            if src.kind == Input::Spyserver {
                ui.small("Nearest supported sample rate is used.");
            }
            if matches!(
                src.kind,
                Input::Rtl | Input::RtlTcp | Input::Soapy | Input::Spyserver
            ) {
                let mut auto = src.gain.is_none();
                if ui
                    .checkbox(
                        &mut auto,
                        if src.kind == Input::Spyserver {
                            "Keep server gain"
                        } else {
                            "Automatic gain"
                        },
                    )
                    .changed()
                {
                    src.gain = if auto { None } else { Some(20.) };
                }
                if let Some(g) = &mut src.gain {
                    if src.kind == Input::Spyserver {
                        ui.add(Slider::new(g, 0.0..=64.0).integer().text("Index"));
                    } else {
                        ui.add(Slider::new(g, 0.0..=52.5).suffix(" dB"));
                    }
                }
                if matches!(src.kind, Input::Rtl | Input::RtlTcp) {
                    ui.add(DragValue::new(&mut src.ppm).suffix(" ppm"));
                }
            }
            if !matches!(src.kind, Input::Wav | Input::Sdrpp) {
                ui.horizontal(|ui| {
                    ui.label("Rate");
                    ui.add(
                        DragValue::new(&mut src.rate)
                            .range(8000..=50000000)
                            .speed(1000)
                            .suffix(" S/s"),
                    );
                });
            }
        });
        #[cfg(feature = "audio")]
        if ui.checkbox(&mut s.audio, "Play audio").changed()
            && let Some(session) = &self.session
        {
            let _ = session.commands.send(Control::Playback(s.audio));
        }
        ui.add_enabled_ui(!live || tunable(src.kind), |ui| {
            ui.horizontal(|ui| {
                ui.label("Center");
                ui.add(
                    DragValue::new(&mut s.tuning.center)
                        .speed(self.prefs.step)
                        .range(0..=100000000000u64)
                        .suffix(" Hz"),
                );
            });
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.tuning.swap, "Swap I/Q");
            ui.checkbox(&mut s.tuning.dc_block, "Block DC");
        });
        if live {
            ui.small("Stop to change the input.");
        }
    }
    fn channel_controls(&mut self, ui: &mut Ui) {
        let v = &mut self.prefs.settings.tuning.vfos[self.active];
        ui.horizontal(|ui| {
            ui.label("Offset");
            let half = self.rate as i32 / 2;
            ui.add(
                DragValue::new(&mut v.offset)
                    .speed(self.prefs.step)
                    .range(-half..=half)
                    .suffix(" Hz"),
            );
            if ui.button("Zero").clicked() {
                v.offset = 0;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Bandwidth");
            ui.add(
                DragValue::new(&mut v.bandwidth)
                    .speed(100)
                    .range(100..=if v.mode == Mode::WFM { 225000 } else { 46000 })
                    .suffix(" Hz"),
            );
        });
        ui.add(Slider::new(&mut v.volume, 0.0..=1.0).text("Volume"));
        ui.add(
            Slider::new(&mut v.squelch, -120.0..=0.)
                .integer()
                .text("Squelch"),
        );
        if v.mode != Mode::RAW {
            ui.checkbox(&mut v.agc, "Audio AGC");
        }
        if matches!(v.mode, Mode::WFM | Mode::NFM) {
            if v.mode == Mode::WFM {
                ui.checkbox(&mut v.stereo, "FM stereo");
            }
            ui.horizontal(|ui| {
                ui.label("De-emphasis");
                for tau in [0, 50, 75] {
                    ui.selectable_value(&mut v.deemphasis, tau, format!("{tau} µs"));
                }
            });
        }
        if v.mode == Mode::CW {
            ui.add(Slider::new(&mut v.pitch, 200..=1800).text("Pitch · Hz"));
        }
    }
    fn record_controls(&mut self, ui: &mut Ui) {
        field(ui, "Output directory", &mut self.prefs.record_dir);
        ui.add_enabled_ui(self.session.is_some() && !self.stopping, |ui| {
            ui.horizontal(|ui| {
                for (audio, label) in [(true, "Audio"), (false, "Baseband")] {
                    let file = if audio {
                        &mut self.recording.audio
                    } else {
                        &mut self.recording.iq
                    };
                    if ui
                        .selectable_label(file.is_some(), format!("● {label}"))
                        .clicked()
                    {
                        *file = if file.is_some() {
                            None
                        } else {
                            let stamp = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_millis();
                            let name = format!(
                                "{label}_{}_{stamp}.wav",
                                self.prefs.settings.tuning.center
                            );
                            Some(PathBuf::from(&self.prefs.record_dir).join(name))
                        };
                        self.send(Control::Record(self.recording.clone()));
                    }
                }
            });
        });
    }
    fn bookmarks(&mut self, ui: &mut Ui) {
        field(ui, "Station name", &mut self.name);
        if ui.button("Save tuned frequency").clicked() {
            let t = &self.prefs.settings.tuning;
            let v = &t.vfos[self.active];
            let hz = t.center.saturating_add_signed(v.offset as i64);
            self.prefs.bookmarks.push(Bookmark {
                name: std::mem::take(&mut self.name),
                hz,
                mode: v.mode,
                bw: v.bandwidth,
            });
        }
        let mut remove = None;
        for i in 0..self.prefs.bookmarks.len() {
            ui.horizontal_wrapped(|ui| {
                let b = &self.prefs.bookmarks[i];
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
                if ui
                    .link(format!(
                        "{} · {:.6} {:?}",
                        b.name,
                        b.hz as f64 / 1e6,
                        b.mode
                    ))
                    .clicked()
                {
                    self.recall(i);
                }
            });
        }
        if let Some(i) = remove {
            self.prefs.bookmarks.remove(i);
        }
        ui.add(Slider::new(&mut self.prefs.scan_db, -110.0..=0.).text("Hold dBFS"));
        if ui
            .add_enabled(
                self.session.is_some() && !self.prefs.bookmarks.is_empty(),
                Button::new(if self.scan.is_some() {
                    "Stop scan"
                } else {
                    "Scan bookmarks"
                }),
            )
            .clicked()
        {
            self.scan = if self.scan.is_some() {
                None
            } else {
                self.recall(0);
                Some((0, Instant::now() + Duration::from_millis(450)))
            };
        }
    }
    fn display_controls(&mut self, ui: &mut Ui) {
        let p = &mut self.prefs;
        ui.add_enabled_ui(self.session.is_none(), |ui| {
            ComboBox::from_label("FFT size")
                .selected_text(p.settings.fft.to_string())
                .show_ui(ui, |ui| {
                    for n in [512, 1024, 2048, 4096, 8192, 16384, 32768, 65536] {
                        ui.selectable_value(&mut p.settings.fft, n, n.to_string());
                    }
                });
        });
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
        ui.add(Slider::new(&mut p.floor, -150.0..=-20.).text("Floor"));
        ui.add(Slider::new(&mut p.range, 20.0..=150.).text("Range"));
        ui.add(Slider::new(&mut p.smoothing, 0.05..=1.0).text("Response"));
        ui.add(Slider::new(&mut p.split, 0.2..=0.8).text("Split"));
        ui.checkbox(&mut p.hold, "Peak hold");
    }
}
