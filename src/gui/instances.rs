//! Persist the user's instance list, but require a local trust decision each launch.
use super::*;
use crate::options::Options;
#[derive(Clone, Serialize, Deserialize)]
struct Instance {
    #[serde(default)]
    uid: u64,
    module: String,
    name: String,
    enabled: bool,
    #[serde(default)]
    source: bool,
    companion: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Manager {
    items: Vec<Instance>,
    #[serde(skip)]
    approved: bool,
    #[serde(skip)]
    available: Vec<String>,
    #[serde(default)]
    sequence: u64,
    #[serde(skip)]
    checked: Option<(Vec<String>, String, usize, String)>,
}
impl Manager {
    pub(super) fn headings(&mut self) -> Vec<(String, String)> {
        let mut seen = std::collections::BTreeSet::new();
        self.sequence = self
            .items
            .iter()
            .map(|i| i.uid)
            .max()
            .unwrap_or(0)
            .max(self.sequence);
        self.items
            .iter_mut()
            .map(|i| {
                if i.uid == 0 || !seen.insert(i.uid) {
                    loop {
                        self.sequence = self.sequence.wrapping_add(1);
                        if self.sequence != 0 && seen.insert(self.sequence) {
                            break;
                        }
                    }
                    i.uid = self.sequence;
                }
                (
                    format!("plugin{}", i.uid),
                    format!(
                        "{} {}",
                        if i.companion { "SDR++" } else { "Plugin" },
                        i.name
                    ),
                )
            })
            .collect()
    }
    pub(super) fn panel(&mut self, ui: &mut egui::Ui, uid: u64) {
        if let Some(i) = self.items.iter_mut().find(|v| v.uid == uid) {
            ui.text_edit_singleline(&mut i.name);
            ui.label(&i.module);
            if ui.checkbox(&mut i.enabled, "Enabled").changed() && i.enabled {
                self.approved = false;
            }
            if !self.approved && i.enabled {
                ui.small("Review enabled plugins in Setup and plugins.");
            }
            if i.source {
                ui.small("Changes take effect on Start.");
            }
        }
    }
    pub(super) fn live_slot(&self, uid: u64) -> Option<(usize, String)> {
        let mut dsp = 0;
        for i in self.items.iter().filter(|i| i.enabled && !i.companion) {
            if !i.source {
                dsp += 1;
            }
            if i.uid == uid {
                let name = std::path::Path::new(&i.module)
                    .file_stem()?
                    .to_string_lossy()
                    .into_owned();
                return Some((if i.source { 0 } else { dsp }, name));
            }
        }
        None
    }
    pub fn empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn can_add(&self) -> bool {
        self.items.iter().filter(|i| !i.companion).count() < crate::options::MAX_INSTANCES
    }
    pub fn add(&mut self, path: String) {
        let name = std::path::Path::new(&path)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.items.push(Instance {
            uid: 0,
            module: path,
            name,
            enabled: true,
            source: false,
            companion: false,
        });
        self.approved = false;
    }
    // Preserve a portable module ID. Never copy an executable path or grant
    // permission to load code as a side effect of reading a profile.
    pub(super) fn import_companion(&mut self, id: &str, name: &str) -> bool {
        if id.is_empty()
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || name.trim().is_empty()
            || name.chars().any(char::is_control)
            || self.items.iter().filter(|i| i.companion).count() >= crate::options::MAX_INSTANCES
        {
            return false;
        }
        self.items.push(Instance {
            uid: 0,
            module: id.into(),
            name: name.into(),
            enabled: false,
            source: false,
            companion: true,
        });
        self.approved = false;
        true
    }
    pub fn ready(&self) -> bool {
        self.approved || self.items.iter().all(|i| !i.enabled || i.source)
    }
    pub fn apply(&self, x: &mut Options) {
        if self.approved {
            for i in self.items.iter().filter(|i| i.enabled) {
                if i.companion {
                    x.sdrpp_plugins.push(format!("{}={}", i.module, i.name));
                } else if i.source {
                    x.plugin_source = Some(i.module.clone());
                } else {
                    x.plugins.push(i.module.clone());
                }
            }
        }
    }
    pub(super) fn inspect(&mut self, ui: &mut egui::Ui, mode: &str, channels: usize) {
        let selected: Vec<_> = self
            .items
            .iter()
            .filter(|i| i.enabled && i.companion)
            .map(|i| format!("{}={}", i.module, i.name))
            .collect();
        if !selected.is_empty() || !mode.trim().is_empty() || self.checked.is_some() {
            let manual = ui.button("Check runtime and modules").clicked();
            if manual
                || self
                    .checked
                    .as_ref()
                    .is_none_or(|(v, m, n, _)| v != &selected || m != mode || *n != channels)
            {
                let result = crate::native::host::preflight(&selected, mode, channels)
                    .unwrap_or_else(|e| format!("Setup needed. {e:#}"));
                self.checked = Some((selected, mode.into(), channels, result));
            }
            if let Some((_, _, _, msg)) = &self.checked {
                ui.small(msg);
            }
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui, note: &mut String) {
        let companion = self.items.iter().filter(|i| i.companion).count();
        ui.small(format!(
            "Native plugins   {}/32    SDR++   {companion}/32",
            self.items.len() - companion
        ));
        if crate::native::host::panel_path().is_none() {
            ui.small("SDR++ modules run together in a separate window.");
        }
        if crate::native::host::bridge_path().is_none() {
            ui.small("Install the SDR++ bridge for live tuning and sample return.");
        }
        if ui.button("Find SDR++ modules").clicked() {
            self.checked = Some((vec![], "refresh".into(), 0, String::new()));
            match crate::native::host::installed() {
                Ok(ids) => self.available = ids,
                Err(e) => *note = e.to_string(),
            }
        }
        if self.items.iter().filter(|i| i.companion).count() < crate::options::MAX_INSTANCES {
            ui.menu_button("Add SDR++ module", |ui| {
                for id in std::iter::once(&String::new()).chain(self.available.iter()) {
                    if ui
                        .button(if id.is_empty() { "Enter module ID" } else { id })
                        .clicked()
                    {
                        let mut n = 1;
                        while self.items.iter().any(|i| i.name == format!("{id} {n}")) {
                            n += 1;
                        }
                        self.items.push(Instance {
                            uid: 0,
                            module: id.clone(),
                            name: format!("{id} {n}"),
                            enabled: true,
                            source: false,
                            companion: true,
                        });
                        self.approved = false;
                        ui.close();
                    }
                }
            });
        }
        let mut remove = None;
        let mut up = None;
        let mut duplicate = None;
        for (index, i) in self.items.iter_mut().enumerate() {
            ui.push_id(("plugin", index), |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut i.enabled, if i.companion { "SDR++" } else { "DSP" })
                        .changed()
                        && i.enabled
                    {
                        self.approved = false;
                    }
                    if index > 0 && ui.small_button("Move up").clicked() {
                        up = Some(index);
                    }
                    if !i.source && ui.small_button("Duplicate").clicked() {
                        duplicate = Some(index);
                    }
                    if ui.small_button("Remove").clicked() {
                        remove = Some(index);
                    }
                });
                if i.companion {
                    if ui
                        .add(egui::TextEdit::singleline(&mut i.module).hint_text("Module ID"))
                        .changed()
                    {
                        self.approved = false;
                    }
                } else {
                    if ui
                        .checkbox(&mut i.source, "Use as I/Q input (select Demo)")
                        .changed()
                    {
                        self.approved = false;
                    }
                    ui.label(&i.module);
                }
                ui.add(egui::TextEdit::singleline(&mut i.name).hint_text("Instance name"));
            });
        }
        if let Some(n) = duplicate
            && self
                .items
                .iter()
                .filter(|i| i.companion == self.items[n].companion)
                .count()
                < crate::options::MAX_INSTANCES
        {
            let mut item = self.items[n].clone();
            item.uid = 0;
            item.enabled = false;
            let base = item.name.clone();
            for index in 2..=self.items.len() + 2 {
                item.name = format!("{base} {index}");
                if self.items.iter().all(|i| i.name != item.name) {
                    break;
                }
            }
            self.items.insert(n + 1, item);
            self.approved = false;
        } else if let Some(n) = remove {
            self.items.remove(n);
        } else if let Some(n) = up {
            self.items.swap(n - 1, n);
        }
        if self.items.iter().filter(|i| i.enabled && i.source).count() > 1 {
            self.approved = false;
            ui.label("Enable only one source plugin.");
            return;
        }
        if !self.empty() {
            ui.checkbox(&mut self.approved, "Trust enabled plugins for this session");
        }
    }
}
#[test]
fn persistence_does_not_authorize_code() {
    let mut m = Manager::default();
    m.add("/tmp/example.so".into());
    m.items.push(Instance {
        uid: 0,
        module: "radio".into(),
        name: "Voice".into(),
        enabled: true,
        source: false,
        companion: true,
    });
    m.approved = true;
    let mut restored: Manager = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
    let mut o = Options::default();
    restored.apply(&mut o);
    assert!(o.plugins.is_empty() && o.sdrpp_plugins.is_empty());
    restored.approved = true;
    restored.items[0].enabled = false;
    restored.apply(&mut o);
    assert_eq!(o.sdrpp_plugins, ["radio=Voice"]);
    assert!(o.plugins.is_empty());
}

#[test]
fn plugin_panel_keys_follow_instances() {
    let mut manager = Manager::default();
    manager.add("one.so".into());
    manager.add("two.so".into());
    let h = manager.headings();
    manager.items.swap(0, 1);
    manager.items[0].name = "Renamed".into();
    let mut copy: Manager =
        serde_json::from_str(&serde_json::to_string(&manager).unwrap()).unwrap();
    assert_eq!(copy.headings()[0].0, h[1].0);
    copy.items.remove(0);
    copy.add("three.so".into());
    let after = copy.headings();
    assert_eq!(after[0].0, h[0].0);
    assert_ne!(after[1].0, h[1].0);
}
