//! Read and write the SDR++ frequency_manager_config.json and list export formats.
use super::*;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::{Read, Write},
};

// SDR++ numbers these differently from Mode::ALL.
pub(super) const MODES: [Mode; 8] = [
    Mode::NFM,
    Mode::WFM,
    Mode::AM,
    Mode::DSB,
    Mode::USB,
    Mode::CW,
    Mode::LSB,
    Mode::RAW,
];
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct List {
    pub name: String,
    pub visible: bool,
    pub items: Vec<Bookmark>,
}
#[derive(Clone, Copy)]
enum Export {
    All,
    List,
    Selected,
}
impl List {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            visible: true,
            items: vec![],
        }
    }
    fn parse(name: &str, value: &Value) -> Result<Self> {
        let mut list = Self::new(name);
        list.visible = value["showOnWaterfall"].as_bool().unwrap_or(true);
        for (name, item) in value["bookmarks"]
            .as_object()
            .context("Missing bookmarks object")?
        {
            let id = item["mode"].as_u64().context("Missing mode")?;
            let mode = *MODES
                .get(usize::try_from(id)?)
                .context("Unknown SDR++ mode")?;
            let hz = item["frequency"].as_f64().context("Missing frequency")?;
            let width = item["bandwidth"].as_f64().context("Missing bandwidth")?;
            ensure!(
                (0.0..=100_000_000_000.).contains(&hz) && (0.0..=50_000_000.).contains(&width),
                "Invalid frequency or bandwidth in {name}"
            );
            list.items.push(Bookmark {
                preset: serde_json::from_value(item["sdr_rs"].clone())
                    .context("Invalid decoder settings")?,
                name: name.clone(),
                hz: hz.round() as u64,
                mode,
                bw: if width == 0. {
                    mode.bandwidth()
                } else {
                    width.round().max(1.) as u32
                },
            });
        }
        Ok(list)
    }
    fn export(&self) -> Result<Value> {
        let mut items = serde_json::Map::new();
        for b in &self.items {
            let mode = MODES.iter().position(|&m| m == b.mode).unwrap();
            ensure!(
                !b.name.trim().is_empty() && !items.contains_key(&b.name),
                "Give each station a unique name"
            );
            items.insert(b.name.clone(), {
                let mut row = json!({"frequency":b.hz,"bandwidth":b.bw,"mode":mode});
                if let Some(d) = &b.preset {
                    row["sdr_rs"] = serde_json::to_value(d)?;
                }
                row
            });
        }
        Ok(json!({"showOnWaterfall":self.visible,"bookmarks":items}))
    }
}
#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub(super) enum Labels {
    Off = 0,
    #[default]
    Top = 1,
    Bottom = 2,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Library {
    #[serde(default)]
    pub labels: Labels,
    #[serde(skip)]
    selected: std::collections::BTreeSet<usize>,
    #[serde(skip)]
    edit: Option<(usize, Bookmark)>,
    pub lists: Vec<List>,
    active: usize,
}
impl Default for Library {
    fn default() -> Self {
        Self {
            lists: vec![List::new("Favorites")],
            active: 0,
            labels: Labels::Top,
            selected: Default::default(),
            edit: None,
        }
    }
}
impl Library {
    pub(super) fn batch(&mut self, paths: &[PathBuf]) -> Result<String> {
        ensure!(
            (1..=64).contains(&paths.len()),
            "Choose between 1 and 64 lists"
        );
        let mut staged = self.clone();
        let before = staged.lists.len();
        let mut size = 0_u64;
        for path in paths {
            size = size.saturating_add(fs::metadata(path)?.len());
            ensure!(
                size <= 32 * 1024 * 1024,
                "Combined list files exceed 32 MiB"
            );
            staged
                .file(path.clone(), None)
                .with_context(|| format!("Import failed for {}", path.display()))?;
        }
        let added = &staged.lists[before..];
        let message = format!(
            "Imported {} stations into {}",
            added.iter().map(|l| l.items.len()).sum::<usize>(),
            added
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        *self = staged;
        Ok(message)
    }
    pub fn migrate(&mut self, old: &mut Vec<Bookmark>) {
        if self.lists.is_empty() {
            *self = Self::default();
        }
        self.active = self.active.min(self.lists.len() - 1);
        self.lists[self.active].items.append(old);
    }
    pub(super) fn current_mut(&mut self) -> &mut List {
        &mut self.lists[self.active]
    }
    pub fn current(&self) -> &List {
        &self.lists[self.active]
    }
    pub(super) fn import(&mut self, value: &Value, stem: &str) -> Result<usize> {
        let mut incoming = Vec::new();
        if let Some(lists) = value["lists"].as_object() {
            for (name, list) in lists {
                incoming.push(List::parse(name, list)?);
            }
        } else {
            incoming.push(List::parse(stem, value)?);
        }
        ensure!(!incoming.is_empty(), "No lists to import");
        let mut used: HashSet<_> = self.lists.iter().map(|l| l.name.clone()).collect();
        let mut selected = self.lists.len();
        let mut count = 0;
        for mut list in incoming {
            if value["selectedList"].as_str() == Some(&list.name) {
                selected = self.lists.len();
            }
            let base = list.name.clone();
            let mut n = 2;
            while !used.insert(list.name.clone()) {
                list.name = format!("{base} ({n})");
                n += 1;
            }
            count += list.items.len();
            self.lists.push(list);
        }
        self.active = selected;
        self.selected.clear();
        self.labels = match value["bookmarkDisplayMode"].as_u64() {
            Some(0) => Labels::Off,
            Some(1) => Labels::Top,
            Some(2) => Labels::Bottom,
            _ => self.labels,
        };
        Ok(count)
    }
    fn export(&self, scope: Export) -> Result<Value> {
        match scope {
            Export::Selected => return self.selected_export(),
            Export::List => return self.current().export(),
            Export::All => {}
        }
        let mut lists = serde_json::Map::new();
        for l in &self.lists {
            ensure!(
                !l.name.trim().is_empty() && !lists.contains_key(&l.name),
                "Give each list a unique name"
            );
            lists.insert(l.name.clone(), l.export()?);
        }
        Ok(
            json!({"lists":lists,"selectedList":self.current().name,"bookmarkDisplayMode":self.labels as u8}),
        )
    }
    fn selected_export(&self) -> Result<Value> {
        let mut out = List::new(&self.current().name);
        out.visible = self.current().visible;
        for &id in &self.selected {
            out.items.push(
                self.current()
                    .items
                    .get(id)
                    .context("Selection changed")?
                    .clone(),
            );
        }
        ensure!(!out.items.is_empty(), "Select bookmarks to export");
        out.export()
    }
    fn bulk(&mut self, destination: Option<usize>, remove: bool) {
        if let Some(to) = destination {
            if to == self.active || to >= self.lists.len() {
                return;
            }
            let items: Vec<_> = self
                .selected
                .iter()
                .filter_map(|&i| self.current().items.get(i).cloned())
                .collect();
            let dst = &mut self.lists[to].items;
            let mut used: HashSet<_> = dst.iter().map(|b| b.name.clone()).collect();
            for mut item in items {
                let base = item.name.clone();
                let mut n = 2;
                while !used.insert(item.name.clone()) {
                    item.name = format!("{base} ({n})");
                    n += 1;
                }
                dst.push(item);
            }
        }
        if remove {
            let mut i = 0;
            self.lists[self.active].items.retain(|_| {
                let keep = !self.selected.contains(&i);
                i += 1;
                keep
            });
        }
        self.selected.clear();
    }
    fn file(&mut self, path: PathBuf, export: Option<Export>) -> Result<String> {
        if let Some(scope) = export {
            let value = self.export(scope)?;
            let data = serde_json::to_vec_pretty(&value)?;
            fs::File::create_new(&path)
                .context("Choose a new filename")?
                .write_all(&data)?;
            Ok(format!("Saved {}", path.display()))
        } else {
            let mut buf = vec![];
            const LIMIT: u64 = 8 * 1024 * 1024;
            fs::File::open(&path)?
                .take(LIMIT + 1)
                .read_to_end(&mut buf)?;
            ensure!(buf.len() as u64 <= LIMIT, "List exceeds 8 MiB");
            let count = self.import(
                &serde_json::from_slice(&buf)?,
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Imported"),
            )?;
            Ok(format!("Imported {count} stations"))
        }
    }
}
impl Radio {
    pub(super) fn bookmarks(&mut self, ui: &mut egui::Ui) {
        let lib = &mut self.prefs.library;
        let old = lib.active;
        egui::ComboBox::from_label("List")
            .selected_text(&lib.current().name)
            .show_ui(ui, |ui| {
                for (i, list) in lib.lists.iter().enumerate() {
                    ui.selectable_value(&mut lib.active, i, &list.name);
                }
            });
        ui.horizontal(|ui| {
            if ui.button("New list").clicked() {
                lib.active = lib.lists.len();
                lib.lists
                    .push(List::new(&format!("List {}", lib.active + 1)));
            }
            if ui
                .add_enabled(lib.lists.len() > 1, egui::Button::new("Delete list…"))
                .clicked()
            {
                self.deleting = true;
            }
        });
        if old != lib.active {
            lib.edit = None;
            lib.selected.clear();
            self.scan = None;
            self.deleting = false;
        }
        if self.deleting {
            ui.horizontal(|ui| {
                if ui.button("Confirm deletion").clicked() {
                    lib.edit = None;
                    lib.lists.remove(lib.active);
                    lib.active = 0;
                    lib.selected.clear();
                    self.scan = None;
                    self.deleting = false;
                }
                if ui.button("Cancel").clicked() {
                    self.deleting = false;
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Labels");
            ui.selectable_value(&mut lib.labels, Labels::Off, "Off");
            ui.selectable_value(&mut lib.labels, Labels::Top, "Top");
            ui.selectable_value(&mut lib.labels, Labels::Bottom, "Bottom");
        });
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Select all").clicked() {
                lib.selected = (0..lib.current().items.len()).collect();
            }
            if !lib.selected.is_empty() {
                if ui.button("Clear").clicked() {
                    lib.selected.clear();
                }
                for (label, remove) in [("Copy to", false), ("Move to", true)] {
                    if lib.lists.len() > 1 {
                        ui.menu_button(label, |ui| {
                            for (i, l) in lib.lists.iter().enumerate() {
                                if i != lib.active && ui.button(&l.name).clicked() {
                                    action = Some((Some(i), remove));
                                    ui.close();
                                }
                            }
                        });
                    }
                }
                ui.menu_button("Delete selected", |ui| {
                    if ui
                        .button(format!("Delete {} stations", lib.selected.len()))
                        .clicked()
                    {
                        action = Some((None, true));
                        ui.close();
                    }
                });
            }
        });
        if let Some((to, remove)) = action {
            lib.edit = None;
            lib.bulk(to, remove);
            if remove {
                self.scan = None;
            }
        }
        let list = &mut lib.lists[lib.active];
        ui.text_edit_singleline(&mut list.name);
        ui.checkbox(&mut list.visible, "Show on waterfall");
        ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("Station name"));
        let simple = ui.button("Save tuned frequency").clicked();
        let with_decoder = ui.button("Save with decoder, rate and gain").clicked();
        if simple || with_decoder {
            let t = &self.prefs.settings.tuning;
            let v = &t.vfos[self.active];
            let hz = t.center.saturating_add_signed(v.offset as i64);
            let name = if self.name.trim().is_empty() {
                format!("{:.6} MHz", hz as f64 / 1e6)
            } else {
                std::mem::take(&mut self.name)
            };
            list.items.push(Bookmark {
                preset: with_decoder
                    .then(|| super::DecoderPreset::capture(&self.prefs.settings, self.active)),
                name,
                hz,
                mode: v.mode,
                bw: v.bandwidth,
            });
        }
        let unlocked = self.tools.field.unlocked();
        let mut recall = None;
        let mut remove = None;
        for (i, b) in list.items.iter_mut().enumerate() {
            ui.push_id((lib.active, i), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let mut checked = lib.selected.contains(&i);
                    if ui.checkbox(&mut checked, "").changed() {
                        if checked {
                            lib.selected.insert(i);
                        } else {
                            lib.selected.remove(&i);
                        }
                    }
                    let label = ui.selectable_label(
                        checked,
                        format!(
                            "{}  {:.6} {:?}{}",
                            b.name,
                            b.hz as f64 / 1e6,
                            b.mode,
                            b.preset
                                .as_ref()
                                .map(|d| format!("  {:?}  {} S/s", d.decoder, d.rate))
                                .unwrap_or_default()
                        ),
                    );
                    if unlocked && label.double_clicked() {
                        recall = Some(i);
                    } else if label.clicked() {
                        let modifiers = ui.input(|i| i.modifiers);
                        if modifiers.shift {
                            let start = lib.selected.first().copied().unwrap_or(i);
                            lib.selected.extend(start.min(i)..=start.max(i));
                        } else if modifiers.command || modifiers.ctrl {
                            if !lib.selected.remove(&i) {
                                lib.selected.insert(i);
                            }
                        } else {
                            lib.selected.clear();
                            lib.selected.insert(i);
                        }
                    }
                    if ui
                        .add_enabled(unlocked, egui::Button::new("Tune").small())
                        .clicked()
                    {
                        recall = Some(i);
                    }
                    if ui.button("Edit").clicked() {
                        lib.edit = Some((i, b.clone()));
                    }
                });
                let mut finish = None;
                if let Some((index, draft)) = lib.edit.as_mut()
                    && *index == i
                {
                    let b = draft;
                    ui.group(|ui| {
                        ui.text_edit_singleline(&mut b.name);
                        ui.add(
                            egui::DragValue::new(&mut b.hz)
                                .range(0..=100_000_000_000u64)
                                .suffix(" Hz"),
                        );
                        egui::ComboBox::from_label("Mode")
                            .selected_text(format!("{:?}", b.mode))
                            .show_ui(ui, |ui| {
                                for m in MODES {
                                    if ui
                                        .selectable_value(&mut b.mode, m, format!("{m:?}"))
                                        .changed()
                                    {
                                        b.bw = m.bandwidth();
                                    }
                                }
                            });
                        ui.add(
                            egui::DragValue::new(&mut b.bw)
                                .clamp_existing_to_range(false)
                                .range(b.mode.min_bandwidth()..=b.mode.max_bandwidth())
                                .suffix(" Hz BW"),
                        );
                        ui.horizontal_wrapped(|ui| {
                            let valid = !b.name.trim().is_empty()
                                && (b.mode.min_bandwidth()..=b.mode.max_bandwidth())
                                    .contains(&b.bw);
                            if ui.add_enabled(valid, egui::Button::new("Apply")).clicked() {
                                finish = Some(true);
                            }
                            if ui.button("Cancel").clicked()
                                || ui.input(|i| i.key_pressed(egui::Key::Escape))
                            {
                                finish = Some(false);
                            }
                            if ui.button("Remove station").clicked() {
                                remove = Some(i);
                                finish = Some(false);
                            }
                        });
                    });
                }
                if let Some(apply) = finish {
                    finish_edit(b, &mut lib.edit, apply);
                }
            });
        }
        if let Some(i) = remove {
            list.items.remove(i);
            lib.selected.clear();
            self.scan = None;
            recall = None;
        }
        ui.add(egui::Slider::new(&mut self.prefs.scan_db, -110.0..=0.).text("Hold dBFS"));
        if ui
            .add_enabled(
                unlocked
                    && self.session.is_some()
                    && !self.scanning_range
                    && !list.items.is_empty(),
                egui::Button::new(if self.scan.is_some() {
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
                let start = list.items.iter().position(|b| {
                    !self.prefs.lockouts.contains(&b.hz) && !self.temporary.contains(&b.hz)
                });
                if start.is_none() {
                    self.note = "All bookmarks excluded".into()
                }
                recall = start;
                start.map(|i| (i, Instant::now() + Duration::from_millis(450)))
            };
        }
        ui.collapsing("SDR++ JSON files", |ui| {
            ui.small("Absolute path or filename in the recorder directory");
            ui.text_edit_singleline(&mut self.list_path);
            picker::browse(ui, &mut self.list_path, false);
            #[cfg(not(target_os = "android"))]
            if ui.button("Import files…").clicked() {
                match picker::lists() {
                    Ok(paths) if !paths.is_empty() => match lib.batch(&paths) {
                        Ok(msg) => {
                            self.scan = None;
                            self.deleting = false;
                            recall = None;
                            self.note = msg;
                        }
                        Err(e) => self.note = format!("{e:#}"),
                    },
                    Ok(_) => {}
                    Err(e) => self.note = e.to_string(),
                }
            }
            ui.horizontal_wrapped(|ui| {
                for (label, op) in [
                    ("Import", None),
                    ("Export selected", Some(Export::Selected)),
                    ("Export list", Some(Export::List)),
                    ("Export all", Some(Export::All)),
                ] {
                    if ui.button(label).clicked() {
                        let path = PathBuf::from(&self.prefs.record_dir).join(&self.list_path);
                        self.note = lib.file(path, op).unwrap_or_else(|e| format!("{e:#}"));
                        if op.is_none() {
                            self.scan = None;
                            self.deleting = false;
                            recall = None;
                        }
                    }
                }
            });
        });
        if let Some(i) = recall {
            self.recall(i);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_preserves_order_and_resolves_collisions() {
        let mut l = Library::default();
        l.import(
            &json!({"bookmarkDisplayMode":2,"bookmarks":{
            "A":{"frequency":1,"mode":0,"bandwidth":1},
            "B":{"frequency":2,"mode":0,"bandwidth":1},
            "C":{"frequency":3,"mode":0,"bandwidth":1}}}),
            "test",
        )
        .unwrap();
        l.selected.extend([2, 0]);
        let v = l.export(Export::Selected).unwrap();
        assert!(v["bookmarks"]["B"].is_null());
        assert_eq!(v["bookmarks"].as_object().unwrap().len(), 2);
        assert_eq!(v["bookmarks"]["C"]["frequency"], 3);

        l.bulk(Some(0), false);
        assert_eq!(l.current().items.len(), 3);
        l.selected.extend([0, 2]);
        l.bulk(Some(0), true);
        assert_eq!(l.current().items[0].name, "B");
        assert_eq!(
            l.lists[0]
                .items
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>(),
            ["A", "C", "A (2)", "C (2)"]
        );
        assert_eq!(l.export(Export::All).unwrap()["bookmarkDisplayMode"], 2);
        assert!(l.selected.is_empty());
        l.selected.insert(0);
        l.bulk(None, true);
        assert!(l.current().items.is_empty());
    }
    #[test]
    fn import_is_atomic_and_preserves_lists_and_wire_modes() {
        let mut lib = Library::default();
        let input = json!({"bookmarks":{"FM":{"frequency":99900000.0,"mode":1,"bandwidth":180000.0},"Test":{"frequency":7100000,"mode":6,"bandwidth":2400}},"showOnWaterfall":false});
        lib.import(&input, "Favorites").unwrap();
        assert_eq!(lib.current().name, "Favorites (2)");
        assert!(!lib.current().visible);
        assert_eq!(lib.current().items[1].mode, Mode::LSB);
        let all = lib.export(Export::All).unwrap();
        let mut copy = Library::default();
        copy.import(&all, "test").unwrap();
        assert_eq!(
            copy.export(Export::List).unwrap(),
            lib.export(Export::List).unwrap()
        );
        let mut bad = all.clone();
        bad["lists"]["Favorites (2)"]["bookmarks"]["FM"]["mode"] = json!(8);
        assert!(lib.import(&bad, "bad").is_err());
        assert_eq!(lib.export(Export::All).unwrap(), all);
    }
}

#[test]
fn batch_conflicts_and_failed_files_do_not_lose_lists() {
    let path = std::env::temp_dir().join(format!("bookmarks-batch-{}.json", std::process::id()));
    fs::write(
        &path,
        r#"{"bookmarks":{"ABC":{"frequency":99900000,"mode":1,"bandwidth":150000}}}"#,
    )
    .unwrap();
    let mut lib = Library::default();
    assert!(
        lib.batch(&[path.clone(), path.with_extension("missing")])
            .is_err()
    );
    assert_eq!(lib.lists.len(), 1);
    let result = lib.batch(&[path.clone(), path.clone()]).unwrap();
    assert_eq!(lib.lists.len(), 3);
    assert!(result.contains("(2)"));
    assert!(lib.batch(&vec![path.clone(); 65]).is_err());
    fs::remove_file(path).unwrap();
}

fn finish_edit(saved: &mut Bookmark, pending: &mut Option<(usize, Bookmark)>, apply: bool) {
    if let Some((_, draft)) = pending.take()
        && apply
    {
        *saved = draft;
    }
}
#[test]
fn decoder_bookmark_round_trip_and_atomic_rejection() {
    use crate::decoder::Kind;
    let mut s = Settings::default();
    s.extra.decoder = Kind::Adsb;
    s.extra.decoder_vfo = 1;
    s.source.rate = 2000000;
    s.source.gain = Some(19.7);
    let mut list = List::new("air");
    list.items.push(Bookmark {
        name: "Traffic".to_owned(),
        hz: 1090000000,
        mode: Mode::NFM,
        bw: 12500,
        preset: Some(DecoderPreset::capture(&s, 0)),
    });
    let mut b = List::parse("air", &list.export().unwrap())
        .unwrap()
        .items
        .remove(0);
    let mut target = Settings::default();
    target.extra.decoder_out = "old-file".into();
    assert_eq!(b.restore(&mut target, 0).unwrap(), 2000000);
    assert_eq!(target.extra.decoder, Kind::Adsb);
    assert_eq!(target.source.center, b.hz);
    assert_eq!(target.source.gain, Some(19.7));
    assert!(target.extra.decoder_out.is_empty());
    b.preset.as_mut().unwrap().rate = 1024000;
    assert!(b.restore(&mut target, 0).is_err());
    assert_eq!(target.source.rate, 2000000);
}
#[test]
fn bookmark_cancel_does_not_commit_mode_or_default_width() {
    let mut saved = Bookmark {
        preset: None,
        name: "FM".into(),
        hz: 99900000,
        mode: Mode::WFM,
        bw: 180000,
    };
    let draft = Bookmark {
        preset: None,
        name: "Voice".into(),
        hz: 120000000,
        mode: Mode::AM,
        bw: 10000,
    };
    let mut edit = Some((0, draft.clone()));
    let before = serde_json::to_value(&saved).unwrap();
    finish_edit(&mut saved, &mut edit, false);
    assert_eq!(serde_json::to_value(&saved).unwrap(), before);
    assert!(edit.is_none());
    finish_edit(&mut saved, &mut Some((0, draft.clone())), true);
    assert_eq!(
        serde_json::to_value(&saved).unwrap(),
        serde_json::to_value(&draft).unwrap()
    );
}
