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

pub fn show(ui: &mut Ui, menu: &mut [Widget]) -> Vec<Action> {
    let mut actions = Vec::new();
    render(ui, menu, &mut actions);
    actions
}

fn boundary(items: &[Widget], column: bool) -> usize {
    let mut depth = 0;
    for (i, w) in items.iter().enumerate() {
        match w.code {
            0x85 | 0x91 | 0x93 => depth += 1,
            0x86 | 0x92 | 0x94 if depth == 0 => return i,
            0x86 | 0x92 | 0x94 => depth -= 1,
            0x82 if column && depth == 0 => return i,
            _ => (),
        }
    }
    items.len()
}

// Use the original labels for outgoing actions, even in nested tables.
fn render(ui: &mut Ui, items: &mut [Widget], actions: &mut Vec<Action>) {
    use eframe::egui::Grid;
    let mut i = 0;
    let mut cell = 0;
    let mut width = None;
    while i < items.len() {
        let code = items[i].code;
        match (code, items[i].args.as_slice()) {
            (0x90, [Text(id), ..]) => {
                let key = ui.make_persistent_id(("open", id));
                ui.data_mut(|m| m.insert_temp(key, true));
                items[i].code = 0xff; // consume the one-shot OpenPopup
            }
            (0x91, [Text(id), ..]) => {
                let name = id.clone();
                let end = i + 1 + boundary(&items[i + 1..], false);
                let key = ui.make_persistent_id(("open", &name));
                let open = ui.data_mut(|m| m.remove_temp::<bool>(key)).unwrap_or(false);
                let title = name
                    .split("##")
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Settings");
                let state = key.with("visible");
                let mut visible =
                    open || ui.data_mut(|m| m.get_temp::<bool>(state).unwrap_or(false));
                if ui.button(title).clicked() {
                    visible = true;
                }
                if visible {
                    let result = eframe::egui::Modal::new(state).show(ui.ctx(), |ui| {
                        ui.heading(title);
                        eframe::egui::ScrollArea::vertical()
                            .max_height(ui.ctx().screen_rect().height() * 0.7)
                            .show(ui, |ui| render(ui, &mut items[i + 1..end], actions));
                        if ui.button("Close").clicked() {
                            ui.close();
                        }
                    });
                    visible = !result.should_close();
                }
                ui.data_mut(|m| m.insert_temp(state, visible));
                i = end;
            }
            (0x93, [_, Int(n), ..]) | (0x82, [Int(n), ..]) if *n > 1 || code == 0x93 => {
                let n = *n as usize;
                let end = i + 1 + boundary(&items[i + 1..], code == 0x82);
                Grid::new(("remote", i))
                    .num_columns(n)
                    .striped(true)
                    .show(ui, |ui| {
                        render(ui, &mut items[i + 1..end], actions);
                    });
                i = if code == 0x82 { end - 1 } else { end };
            }
            (0x85, _) => {
                let end = i + 1 + boundary(&items[i + 1..], false);
                ui.vertical(|ui| render(ui, &mut items[i + 1..end], actions));
                i = end;
            }
            (0x95, _) => {
                if cell > 0 {
                    ui.end_row();
                }
                cell = 0;
            }
            (0x96, [Int(n)]) => {
                if cell > *n {
                    ui.end_row();
                    cell = 0;
                }
                while cell < *n {
                    ui.label("");
                    cell += 1;
                }
            }
            (0x97, [Float(n)]) => width = Some(*n),
            (0, _) => width = Some(-1.),
            (0x80..=0x8f, _) if code != 0x82 && code != 0x83 => {
                let mut end = i + 1;
                while end + 1 < items.len()
                    && items[end].code == 1
                    && matches!(items[end + 1].code, 0x80 | 0x81 | 0x84 | 0x87..=0x8f)
                {
                    end += 2;
                }
                ui.push_id(i, |ui| {
                    if let Some(w) = width.take() {
                        let available = ui.available_width().clamp(1., 2048.);
                        ui.set_width(if w > 0. { w.min(available) } else { available });
                    }
                    let mut draw = |ui: &mut Ui| {
                        for j in (i..end).step_by(2) {
                            if let Some(a) = ui.push_id(j, |ui| control(ui, &mut items[j])).inner {
                                actions.push(a);
                            }
                        }
                    };
                    if end > i + 1 {
                        ui.horizontal_wrapped(draw);
                    } else {
                        draw(ui);
                    }
                });
                i = end - 1;
                cell += 1;
            }
            _ => (),
        }
        i += 1;
    }
}

#[test]
fn remote_popup_consumes_open_then_dismisses_and_reopens() {
    use eframe::egui;
    let ctx = egui::Context::default();
    let mut widgets = [0x90, 0x91, 0x92].map(|code| Widget {
        code,
        disabled: false,
        args: vec![Text("Radio##popup".into())],
    });
    let frame = |widgets: &mut [Widget], escape: bool| {
        let mut input = egui::RawInput::default();
        if escape {
            input.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            });
        }
        let mut visible = false;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(show(ui, widgets).is_empty());
                let state = ui
                    .make_persistent_id(("open", "Radio##popup"))
                    .with("visible");
                visible = ui.data(|m| m.get_temp::<bool>(state).unwrap_or(false));
            });
        });
        visible
    };
    assert!(frame(&mut widgets, false));
    assert_eq!(widgets[0].code, 0xff);
    assert!(!frame(&mut widgets, true));
    widgets[0].code = 0x90;
    assert!(frame(&mut widgets, false));
}
