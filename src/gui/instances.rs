//! Persist the user's instance list, but require a local trust decision each launch.
use super::*;
use crate::options::Options;
#[derive(Clone, Serialize, Deserialize)]
struct Instance {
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
}
impl Manager {
    pub fn empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn can_add(&self) -> bool {
        self.items.iter().filter(|i| !i.companion).count() < 16
    }
    pub fn add(&mut self, path: String) {
        let name = std::path::Path::new(&path)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.items.push(Instance {
            module: path,
            name,
            enabled: true,
            source: false,
            companion: false,
        });
        self.approved = false;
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
    pub fn show(&mut self, ui: &mut egui::Ui, note: &mut String) {
        let companion = self.items.iter().filter(|i| i.companion).count();
        ui.small(format!(
            "Native plugins   {}/16    SDR++   {companion}/16",
            self.items.len() - companion
        ));
        if crate::native::host::panel_path().is_none() {
            ui.small("SDR++ modules run together in a separate window.");
        }
        if crate::native::host::bridge_path().is_none() {
            ui.small("Install the SDR++ bridge for live tuning and sample return.");
        }
        if ui.button("Find SDR++ modules").clicked() {
            match crate::native::host::installed() {
                Ok(ids) => self.available = ids,
                Err(e) => *note = e.to_string(),
            }
        }
        if self.items.iter().filter(|i| i.companion).count() < 16 {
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
                < 16
        {
            let mut item = self.items[n].clone();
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
