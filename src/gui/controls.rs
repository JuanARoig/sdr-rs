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
fn field(ui: &mut Ui, label: &str, text: &mut String) {
    ui.label(label);
    ui.add(TextEdit::singleline(text).desired_width(ui.available_width()));
}
// Keep partial text out of the receiver settings. A rate change can move
// a VFO outside the capture, but only an offset edit should move the VFO.
fn rate_control(ui: &mut Ui, rate: &mut u32) -> egui::Response {
    ui.add(
        DragValue::new(rate)
            .range(8000..=50000000)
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
                && self.recording == Paths::default()
                && !self.scanning_range
                && (!live
                    || (s.extra.iq_vfo.is_none() && s.extra.decoder == crate::decoder::Kind::Off))
                && ui
                    .button("−")
                    .on_hover_text("Remove selected receiver")
                    .clicked()
            {
                t.vfos.remove(self.active);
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
                        !live || s.extra.rig_if != 0 || tunable(s.source.kind),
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
        let epoch = self.layout_epoch;
        for id in self.prefs.order.clone() {
            let result = CollapsingHeader::new(RichText::new(LABELS[id]).strong().size(15.))
                .id_salt(("panel", self.layout_epoch, id))
                .default_open(self.prefs.open[id])
                .show(ui, |ui| match id {
                    0 => self.source_controls(ui),
                    1 => self.channel_controls(ui),
                    2 => self.record_controls(ui),
                    3 => self.range_controls(ui),
                    4 => self.bookmarks(ui),
                    5 => self.display_controls(ui),
                    6 => self.network_controls(ui),
                    7 => self.decoder_controls(ui),
                    _ => self.setup_controls(ui),
                });
            if epoch != self.layout_epoch {
                break;
            }
            self.prefs.open[id] =
                result.fully_open() || (!result.fully_closed() && self.prefs.open[id]);
            ui.separator();
        }
        if ui.button("Save settings").clicked() {
            self.note = "Settings saved".into();
            self.store();
        }
        ui.add_space(14.);
    }
    fn network_controls(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(self.session.is_none(), |ui| {
            let s = &mut self.prefs.settings;
            field(ui, "Audio destination · UDP PCM16", &mut s.udp_audio);
            field(ui, "I/Q destination · UDP CF32", &mut s.udp_iq);
            use crate::stream::Sample;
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
                ui.add(
                    DragValue::new(&mut x.iq_rate)
                        .range(8000..=50000000)
                        .suffix(" S/s"),
                );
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
            field(ui, "Rigctl bind address", &mut s.rigctl);
            ui.small("Use host:port. Leave empty to disable.");
        });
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
                        #[cfg(not(target_os="android"))]
                        (Input::Native,"Native SDR drivers"),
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
                src.remote_setup=false;
                src.address = match src.kind {
                    Input::Native=>{src.rate=2500000;"airspy"},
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
                        let names = self.usb.devices();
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
                Input::Native=>{
                    ComboBox::from_label("Driver").selected_text(&src.address).show_ui(ui,|ui|{
                        for &(key,label,rate) in crate::native::DRIVERS{
                            if ui.selectable_label(src.address==key,label).clicked(){src.address=key.into();src.rate=rate;src.remote_setup=crate::native::hosted(key);}
                        }
                    });
                    if crate::native::hosted(&src.address){ui.small("Uses an installed SDR++ source module. Choose the device and rate after Start.");}
                    else{ui.small("Uses the first device and the installed vendor library.");}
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
                    for fmt in [Format::Cu8, Format::Cs8, Format::Cs16, Format::Cs32, Format::Cf32] {
                        ui.selectable_value(&mut src.format, fmt, format!("{fmt:?}"));
                    }
                });
            }
            if src.kind == Input::Sdrpp {
                use crate::protocol::Pcm;
                ui.checkbox(&mut src.compression, "Zstandard compression");
                ui.horizontal(|ui| {
                    for f in [Pcm::I8, Pcm::I16, Pcm::F32] {
                        ui.selectable_value(&mut src.remote_format, f, format!("{f:?}"));
                    }
                });
                ui.checkbox(&mut src.remote_setup, "Configure server before streaming");
            }
            if src.kind == Input::Spyserver {
                ui.small("Nearest supported sample rate is used.");
            }
            ui.horizontal_wrapped(|ui|{
                ui.label("Decimate");
                for n in [1,2,4,8,16,32,64]{ui.selectable_value(&mut s.extra.decimate,n,format!("{n}×"));}
            });
            if !matches!(src.kind, Input::Wav | Input::Sdrpp) && !(src.kind==Input::Native && crate::native::hosted(&src.address)) {
                ui.horizontal(|ui| {
                    ui.label("Rate");
                    rate_control(ui, &mut src.rate);
                });
            }
        });
        if let Some(menu) = &mut self.menu
            && let Some(session) = &self.session
        {
            ui.separator();
            ui.strong("Remote source");
            for (i, item) in menu.iter_mut().enumerate() {
                if let Some(action) = ui.push_id(i, |ui| remote::control(ui, item)).inner {
                    let _ = session.commands.send(Control::Action(action));
                }
            }
            if self.preparing && ui.button("Begin streaming").clicked() {
                let _ = session.commands.send(Control::Begin);
            }
            ui.separator();
        }
        let before = src.clone();
        let rtl = matches!(src.kind, Input::Rtl | Input::RtlTcp);
        ui.add_enabled_ui(!live || (rtl && self.samples > 0 && !self.stopping), |ui| {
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
                            "Automatic tuner gain"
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
                    if src.bias_tee {
                        if ui.button("Disable bias tee").clicked() { src.bias_tee = false; }
                    } else if self.confirm_bias {
                        ui.colored_label(AMBER,"Bias tee applies DC to the antenna port. Enable only for compatible equipment.");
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
            }
        });
        if rtl
            && *src != before
            && let Some(session) = &self.session
        {
            let _ = session.commands.send(Control::Rtl(src.clone()));
        }
        #[cfg(feature = "audio")]
        if ui.checkbox(&mut s.audio, "Play audio").changed()
            && let Some(session) = &self.session
        {
            let _ = session.commands.send(Control::Playback(s.audio));
        }
        ui.add_enabled_ui(!live || s.extra.rig_if != 0 || tunable(src.kind), |ui| {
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
            let step = match v.snap_hz {
                0 => self.prefs.step,
                n => n as i32,
            };
            offset_control(ui, &mut v.offset, step, self.rate);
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
        ui.add(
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
                    use crate::rds::Region;
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut v.rds_region,
                            Region::NorthAmerica,
                            "RBDS · N. America",
                        );
                        ui.selectable_value(&mut v.rds_region, Region::Europe, "RDS · Europe");
                    });
                    if let Some(Some(d)) = self.details.get(self.active) {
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
                Some(t) => format!("{:.1} Hz", t as f32 / 10.),
            };
            ComboBox::from_label("CTCSS")
                .selected_text(label(v.ctcss))
                .show_ui(ui, |ui| {
                    for t in [None, Some(0)]
                        .into_iter()
                        .chain(crate::filters::TONES.into_iter().map(Some))
                    {
                        ui.selectable_value(&mut v.ctcss, t, label(t));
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
                if ui.button("Refresh audio outputs").clicked() {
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
            }
        });
        if v.mode == Mode::CW {
            ui.add(Slider::new(&mut v.pitch, 200..=1800).text("Pitch · Hz"));
        }
    }
    fn record_controls(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(self.recording == Paths::default(), |ui| {
            let options = &mut self.prefs.settings.recording;
            ComboBox::from_label("Record audio")
                .selected_text(
                    options
                        .vfo
                        .map_or("Mix".to_owned(), |i| format!("VFO {}", i.saturating_add(1))),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut options.vfo, None, "Mix");
                    for i in 0..self.prefs.settings.tuning.vfos.len() {
                        ui.selectable_value(&mut options.vfo, Some(i), format!("VFO {}", i + 1));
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
                ui.checkbox(&mut options.mono, "Mono audio");
                ui.checkbox(&mut options.skip_silence, "Skip silence");
            });
            ui.add(Slider::new(&mut options.gain_db, -60.0..=24.).text("Audio gain · dB"));
            if options.skip_silence {
                ui.add(Slider::new(&mut options.threshold_db, -110.0..=0.).text("Gate dBFS"));
                ui.add(
                    DragValue::new(&mut options.hang_ms)
                        .range(0..=60000)
                        .suffix(" ms tail"),
                );
            }
        });
        field(ui, "Output directory", &mut self.prefs.record_dir);
        field(ui, "WAV file name", &mut self.prefs.record_template);
        ui.small("{kind}  {date}  {time}  {ms}  {hz}  {vfo}  {mode}");
        ui.checkbox(&mut self.prefs.record_utc, "UTC time");
        match crate::sink::recording_name(
            &self.prefs.record_template,
            self.prefs.record_utc,
            true,
            &self.prefs.settings,
            SystemTime::now(),
        ) {
            Ok(n) => {
                ui.small(n);
            }
            Err(e) => {
                ui.colored_label(AMBER, e.to_string());
            }
        }
        ui.add_enabled_ui(
            self.session.is_some() && !self.stopping && !self.preparing,
            |ui| {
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
            ui.checkbox(&mut plan.reverse, "Scan downward");
            ui.checkbox(&mut plan.fft_search, "Skip quiet channels using FFT");
            if plan.fft_search {
                ui.add(Slider::new(&mut plan.passband_pct, 1..=100).text("Passband %"));
            }
            ui.add(Slider::new(&mut plan.threshold, -110.0..=0.).text("Hold dBFS"));
        });
        let plan = *plan;
        if self.scanning_range {
            ui.horizontal(|ui| {
                if ui.button("Stop scan").clicked() {
                    self.scanning_range = false;
                    self.send(Control::Scan(None));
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
                self.session.is_some() && !self.stopping && self.scan.is_none(),
                Button::new(format!("Scan on VFO {}", self.active + 1)),
            )
            .clicked()
        {
            self.scanning_range = true;
            self.send(Control::Scan(Some((self.active, plan))));
        }
    }
    fn display_controls(&mut self, ui: &mut Ui) {
        let p = &mut self.prefs;
        ui.add_enabled_ui(self.session.is_none(), |ui| {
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
            ui.add(Slider::new(&mut p.settings.fft_fps, 1..=60).text("FFT FPS"));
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
        ui.add(Slider::new(&mut p.snr_response, 0.01..=1.).text("SNR response"));
        ui.checkbox(&mut p.waterfall, "Waterfall");
        if p.waterfall {
            ui.add(Slider::new(&mut p.split, 0.2..=0.8).text("Split"));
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
            .add(Slider::new(&mut p.scale, 0.75..=2.0).text("UI scale"))
            .changed()
        {
            ui.ctx().set_zoom_factor(p.scale);
        }
        ui.add(Slider::new(&mut p.menu_width, 240.0..=440.).text("Menu width"));
    }
}
impl Radio {
    fn decoder_controls(&mut self, ui: &mut Ui) {
        use crate::decoder::Kind;
        ui.add_enabled_ui(self.session.is_none() && !self.waiting_usb(), |ui| {
            let x = &mut self.prefs.settings.extra;
            ui.horizontal_wrapped(|ui| {
                for (id, label) in [
                    (Kind::Off, "Off"),
                    (Kind::Atv, "ATV"),
                    (Kind::Meteor, "Meteor"),
                    (Kind::Pocsag, "POCSAG"),
                    (Kind::M17, "M17"),
                ] {
                    if ui.selectable_value(&mut x.decoder, id, label).changed() {
                        x.decoder_out.clear();
                    }
                }
            });
            if x.decoder == Kind::Off {
                return;
            }
            ui.add(
                DragValue::new(&mut x.decoder_vfo)
                    .range(1..=self.prefs.settings.tuning.vfos.len())
                    .prefix("VFO "),
            );
            match x.decoder {
                Kind::Atv => {
                    ui.checkbox(&mut x.ntsc, "NTSC timing (default PAL)");
                    ui.small("AM video carrier, grayscale PGM fields");
                }
                Kind::Meteor => {
                    ui.horizontal(|ui| {
                        for rate in [72000, 80000] {
                            ui.selectable_value(&mut x.meteor_baud, rate, format!("{rate} Bd"));
                        }
                    });
                    ui.checkbox(&mut x.oqpsk, "OQPSK");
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
        });
        ui.label(&self.decoded);
        if let Some(tex) = &self.preview {
            ui.add(egui::Image::new(tex).max_width(ui.available_width()));
        }
    }
    fn setup_controls(&mut self, ui: &mut Ui) {
        ui.collapsing("Menu order", |ui| {
            let n = self.prefs.order.len();
            for (i, id) in self.prefs.order.clone().into_iter().enumerate() {
                ui.push_id(id, |ui| {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(i > 0, Button::new("↑")).clicked() {
                            self.prefs.order.swap(i, i - 1);
                        }
                        if ui.add_enabled(i + 1 < n, Button::new("↓")).clicked() {
                            self.prefs.order.swap(i, i + 1);
                        }
                        ui.label(LABELS[id]);
                    })
                });
            }
        });
        ui.add_enabled_ui(self.session.is_none() && !self.waiting_usb(), |ui| {
            self.setup_stopped(ui)
        });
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
            if cfg!(feature = "audio") {
                ui.checkbox(&mut x.portaudio, "PortAudio · default output");
            }
            field(ui, "Discord application ID", &mut x.discord_id);
            ui.small("Shares mode and channel count with Discord. Clear to disable.");
            ui.separator();
            ui.strong("DSP plugins");
            ui.small("Only load trusted native code. Instances last until the app closes.");
            field(ui, "Absolute library path", &mut self.plugin_path);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Install copy").clicked() {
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
                        !self.plugin_path.is_empty() && x.plugins.len() < 16,
                        Button::new("Add instance"),
                    )
                    .clicked()
                {
                    x.plugins.push(self.plugin_path.clone());
                }
            });
            let mut remove = None;
            for (i, path) in x.plugins.clone().iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            std::path::Path::new(path)
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy(),
                        );
                        if i > 0 && ui.small_button("↑").clicked() {
                            x.plugins.swap(i, i - 1);
                        }
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    })
                });
            }
            if let Some(i) = remove {
                x.plugins.remove(i);
            }
        }
        ui.separator();
        field(ui, "SDR++ settings folder", &mut self.profile_path);
        ui.small("Replaces current controls and lists. Skips plugin paths, network addresses and bias power.");
        if ui.button("Import profile").clicked() {
            match profile::load(std::path::Path::new(&self.profile_path)) {
                Ok(mut p) => {
                    if cfg!(target_os = "android") {
                        p.record_dir = self.dir.to_string_lossy().into_owned();
                    }
                    self.layout_epoch = self.layout_epoch.wrapping_add(1);
                    self.confirm_bias = false;
                    self.active = 0;
                    self.scan = None;
                    self.scope = Default::default();
                    ui.ctx().set_zoom_factor(p.scale);
                    self.note = format!(
                        "Imported {} VFOs. Check the {:?} source before Start.",
                        p.settings.tuning.vfos.len(),
                        p.settings.source.kind
                    );
                    self.prefs = p;
                }
                Err(e) => self.note = format!("{e:#}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, RawInput};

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
