use crate::remote::{Action, Value::*, Widget};
use eframe::egui::{ComboBox, DragValue, Slider, Ui};
pub fn control(ui: &mut Ui, w: &mut Widget) -> Option<Action> {
    let code = w.code;
    ui.add_enabled_ui(!w.disabled, |ui| {
        let (first, args) = w.args.split_first_mut()?;
        if code == 0x8f {
            if let Some(Text(s)) = args.last() {
                ui.label(s.as_str());
            }
            return None;
        }
        let Text(id) = first else { return None };
        let label = id.split("##").next().unwrap_or_default();
        let val = match (code, args) {
            (0x87 | 0x8e, _) => {
                ui.label(label);
                return None;
            }
            (0x80, [Int(i), Text(options), ..]) => {
                let names: Vec<_> = options.split_terminator('\0').collect();
                let old = *i;
                ComboBox::from_label(label)
                    .selected_text(*names.get(*i as usize).unwrap_or(&"Select…"))
                    .show_ui(ui, |ui| {
                        for (j, name) in names.iter().enumerate() {
                            ui.selectable_value(i, j as i32, *name);
                        }
                    });
                (*i != old).then_some(Int(*i))
            }
            (0x81, _) => ui.button(label).clicked().then_some(Bool(true)),
            (0x84, [Bool(b)]) => ui.radio(*b, label).clicked().then_some(Bool(true)),
            (0x8b, [Bool(b)]) => ui.checkbox(b, label).changed().then_some(Bool(*b)),
            (0x88, [Int(i), Int(lo), Int(hi), ..]) if *lo <= *hi => ui
                .add(Slider::new(i, *lo..=*hi).text(label))
                .changed()
                .then_some(Int(*i)),
            (0x8a, [Int(i), Int(step), ..]) => ui
                .add(DragValue::new(i).speed((*step).max(1)).prefix(label))
                .changed()
                .then_some(Int(*i)),
            (0x89 | 0x8c, [Float(v), Float(lo), Float(hi), tail @ ..]) if *lo <= *hi => {
                let mut slider = Slider::new(v, *lo..=*hi).text(label);
                if let Some(Float(step)) = tail.first()
                    && *step > 0.
                {
                    slider = slider.step_by(*step as f64);
                }
                ui.add(slider).changed().then_some(Float(*v))
            }
            (0x8d, [Text(s), Int(size), ..]) => {
                ui.label(label);
                let limit = size.saturating_sub(1).clamp(0, 4096) as usize;
                let r = ui.text_edit_singleline(s);
                if s.len() > limit {
                    s.truncate(s.floor_char_boundary(limit));
                }
                r.lost_focus().then(|| Text(s.clone()))
            }
            _ => None,
        };
        val.map(|v| Action(id.clone(), v))
    })
    .inner
}
