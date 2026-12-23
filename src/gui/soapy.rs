use super::*;
use crate::source::{
    SourceConfig,
    soapy::{self, Capabilities},
};
enum ResultSet {
    Devices(Vec<String>),
    Controls(String, u8, Capabilities),
}
#[derive(Default)]
pub(super) struct Picker {
    devices: Vec<String>,
    controls: Option<(String, u8, Capabilities)>,
    task: Option<std::thread::JoinHandle<anyhow::Result<ResultSet>>>,
    message: String,
}
impl Picker {
    pub fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }
    pub fn show(&mut self, ui: &mut egui::Ui, src: &mut SourceConfig) {
        if self.busy() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(80));
            return;
        }
        if let Some(t) = self.task.take() {
            self.message.clear();
            match t
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Detection failed")))
            {
                Ok(ResultSet::Devices(d)) => {
                    if d.is_empty() {
                        self.message = "No devices found".into()
                    }
                    self.devices = d;
                }
                Ok(ResultSet::Controls(a, ch, c)) => self.controls = Some((a, ch, c)),
                Err(e) => self.message = e.to_string(),
            }
        }
        if ui.button("Find SoapySDR devices").clicked() {
            self.task = Some(std::thread::spawn(|| {
                soapy::discover().map(ResultSet::Devices)
            }));
        }
        for d in &self.devices {
            if ui
                .selectable_value(&mut src.address, d.clone(), d)
                .changed()
            {
                src.hardware = Default::default();
                src.gain = None;
            }
        }
        ui.text_edit_singleline(&mut src.address);
        let h = &mut src.hardware;
        ui.add(egui::DragValue::new(&mut h.channel).prefix("RX channel "));
        if ui.button("Read controls").clicked() {
            let a = src.address.clone();
            let ch = h.channel;
            self.task = Some(std::thread::spawn(move || {
                let c = soapy::inspect(&a, ch.into())?;
                Ok(ResultSet::Controls(a, ch, c))
            }));
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        self.adjust(ui, src, false);
    }
    pub fn adjust(&self, ui: &mut egui::Ui, src: &mut SourceConfig, live: bool) {
        let h = &mut src.hardware;
        let Some((a, ch, c)) = &self.controls else {
            return;
        };
        if a != &src.address || *ch != h.channel {
            return;
        }
        if !live && !c.rates.is_empty() {
            egui::ComboBox::from_label("Device rates")
                .selected_text(format!("{} S/s", src.rate))
                .show_ui(ui, |ui| {
                    for r in &c.rates {
                        let min = (r.minimum.ceil() as u32).max(8000);
                        let max = (r.maximum.floor() as u32).min(crate::source::MAX_IQ_RATE);
                        if min > max {
                            continue;
                        }
                        if min == max {
                            ui.selectable_value(&mut src.rate, min, format!("{min} S/s"));
                        } else {
                            let mut rate = src.rate.clamp(min, max);
                            if ui
                                .add(
                                    egui::Slider::new(&mut rate, min..=max)
                                        .step_by(r.step.max(1.))
                                        .suffix(" S/s"),
                                )
                                .changed()
                            {
                                src.rate = rate;
                            }
                        }
                    }
                });
        }
        egui::ComboBox::from_label("Antenna")
            .selected_text(if h.rx_antenna.is_empty() {
                "Default"
            } else {
                &h.rx_antenna
            })
            .show_ui(ui, |ui| {
                if !live {
                    ui.selectable_value(&mut h.rx_antenna, String::new(), "Default");
                }
                for port in &c.antennas {
                    ui.selectable_value(&mut h.rx_antenna, port.clone(), port);
                }
            });
        egui::ComboBox::from_label("Bandwidth")
            .selected_text(h.rf_filter.map_or("Default".into(), |v| format!("{v} Hz")))
            .show_ui(ui, |ui| {
                if !live {
                    ui.selectable_value(&mut h.rf_filter, None, "Default");
                }
                for r in &c.bandwidths {
                    if r.minimum == r.maximum {
                        ui.selectable_value(
                            &mut h.rf_filter,
                            Some(r.minimum as u32),
                            format!("{} Hz", r.minimum),
                        );
                    } else if r.minimum < r.maximum {
                        let mut bw = h.rf_filter.unwrap_or(src.rate);
                        if ui
                            .add(
                                egui::DragValue::new(&mut bw)
                                    .range(r.minimum..=r.maximum)
                                    .speed(r.step.max(1.))
                                    .suffix(" Hz"),
                            )
                            .changed()
                        {
                            h.rf_filter = Some(bw);
                        }
                    }
                }
            });
        for (name, r, initial) in &c.gains {
            ui.push_id(name, |ui| {
                let mut on = h.stages.iter().any(|(n, _)| n == name);
                if ui.checkbox(&mut on, name).changed() {
                    h.stages.retain(|(n, _)| n != name);
                    if on {
                        h.stages.push((name.clone(), *initial));
                    }
                }
                if let Some((_, db)) = h.stages.iter_mut().find(|(n, _)| n == name) {
                    let mut slider = egui::Slider::new(db, r.minimum..=r.maximum).suffix(" dB");
                    if r.step > 0. {
                        slider = slider.step_by(r.step)
                    }
                    ui.add(slider);
                }
            });
        }
    }
}
