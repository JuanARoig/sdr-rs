//! Native desktop DSP ABI. Libraries have the same privileges as the user.
//! Only load explicitly selected, trusted absolute paths. No saved profile can supply one.
use anyhow::{Context, Result, ensure};
use libloading::Library;
use rustfft::num_complex::Complex32 as C;
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    ptr::NonNull,
};

pub use crate::native::host::run_core;
const PANEL_ITEMS: usize = 64;
const MAX_TEXT_BYTES: usize = 256;
type ReadIq = unsafe extern "C" fn(*mut c_void, *mut f32, usize, u64) -> isize;
type Sink = unsafe extern "C" fn(*mut c_void, *const f32, usize, u64) -> i32;
type AudioSink = unsafe extern "C" fn(*mut c_void, *const f32, usize, usize, u64, u32) -> i32;
type Panel = unsafe extern "C" fn(*mut c_void, u32, *mut Parameter) -> i32;
type SetText = unsafe extern "C" fn(*mut c_void, u32, *const u8, usize) -> i32;
type Set = unsafe extern "C" fn(*mut c_void, u32, f32) -> i32;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Parameter {
    pub label: [u8; 48],
    pub min: f32,
    pub max: f32,
    pub value: f32,
    pub toggle: u32,
}
impl Parameter {
    pub fn name(&self) -> &str {
        std::str::from_utf8(self.label.split(|b| *b == 0).next().unwrap_or_default())
            .unwrap_or_default()
    }
    pub fn choices(&self) -> impl Iterator<Item = &str> {
        self.name().split('|').skip(1)
    }
    fn valid(&self) -> bool {
        !self.name().is_empty()
            && self.min.is_finite()
            && self.max.is_finite()
            && self.min < self.max
            && (self.min..=self.max).contains(&self.value)
            && match self.toggle {
                0 | 3 => true,
                5 => {
                    self.min == 0.
                        && self.max.fract() == 0.
                        && self.value.fract() == 0.
                        && self.max < 32.
                        && !self.name().starts_with('|')
                        && self.choices().all(|s| !s.is_empty())
                        && self.choices().count() == self.max as usize + 1
                }
                6 | 7 => self.min == 0. && self.max == 1. && self.value == 0.,
                1 | 4 => self.min == 0. && self.max == 1. && matches!(self.value, 0. | 1.),
                2 => [self.min, self.max, self.value]
                    .iter()
                    .all(|x| x.fract() == 0. && x.abs() <= 16_777_216.),
                _ => false,
            }
    }
}
#[derive(Clone)]
pub struct PanelInfo {
    pub index: usize,
    pub name: String,
    pub params: Vec<Parameter>,
    pub text: std::collections::BTreeMap<usize, String>,
}
type Audio = unsafe extern "C" fn(*mut c_void, *mut f32, usize, usize, u64, u32) -> i32;
type Create = unsafe extern "C" fn(u32) -> *mut c_void;
type Process = unsafe extern "C" fn(*mut c_void, *mut f32, usize, u64) -> i32;
type Destroy = unsafe extern "C" fn(*mut c_void);
/// Fixed-size C ABI. Payload meaning is defined by the plugin topic.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Message {
    pub topic: u32,
    pub body: [u8; 32],
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Overlay {
    pub offset: i32,
    pub width: u32,
    pub rgb: [u8; 3],
    pub label: [u8; 32],
}
impl Overlay {
    pub fn text(&self) -> Result<&str> {
        let label = std::str::from_utf8(self.label.split(|v| *v == 0).next().unwrap_or_default())?;
        ensure!(!label.chars().any(char::is_control), "Invalid overlay text");
        Ok(label)
    }
}
type Publish = unsafe extern "C" fn(*mut c_void, u32, *mut Message) -> i32;
type Receive = unsafe extern "C" fn(*mut c_void, u32, *const Message) -> i32;
type Draw = unsafe extern "C" fn(*mut c_void, u32, *mut Overlay) -> i32;
type Plot = unsafe extern "C" fn(*mut c_void, *mut f32, u32) -> i32;
type Move = unsafe extern "C" fn(*mut c_void, u32, i32) -> i32;
#[derive(Clone, Debug, Default)]
pub struct Marker {
    item: Overlay,
    pub owner: usize,
    pub index: u32,
    pub movable: bool,
}
impl std::ops::Deref for Marker {
    type Target = Overlay;
    fn deref(&self) -> &Overlay {
        &self.item
    }
}
struct Instance {
    plot: Option<Plot>,
    move_marker: Option<Move>,
    set_text: Option<SetText>,
    path: String,
    publish: Option<Publish>,
    receive: Option<Receive>,
    draw: Option<Draw>,
    sink: Option<Sink>,
    audio_sink: Option<AudioSink>,
    read: Option<ReadIq>,
    set: Option<Set>,
    panel: PanelInfo,
    state: NonNull<c_void>,
    process: Option<Process>,
    audio: Option<Audio>,
    destroy: Destroy,
    _library: Library,
}
impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: a successful create is paired with exactly one destroy before unload.
        unsafe { (self.destroy)(self.state.as_ptr()) }
    }
}
fn validate_path(p: &Path) -> Result<()> {
    ensure!(
        !cfg!(target_os = "android"),
        "Native plugins are desktop only"
    );
    ensure!(
        p.is_absolute()
            && p.is_file()
            && p.extension().and_then(|s| s.to_str()) == Some(std::env::consts::DLL_EXTENSION),
        "Select an absolute path to a native plugin for this OS"
    );
    Ok(())
}
pub fn install(path: &Path, dir: &Path) -> Result<PathBuf> {
    use std::io::Write;
    validate_path(path)?;
    let name = path.file_name().context("Missing plugin name")?;
    let bytes = std::fs::read(path)?;
    ensure!(!bytes.is_empty(), "Empty plugin");
    let folder = dir.join("plugins");
    std::fs::create_dir_all(&folder)?;
    let dest = folder.join(name);
    std::fs::File::create_new(&dest)?.write_all(&bytes)?;
    Ok(dest)
}
pub struct Chain(Vec<Instance>);
impl Chain {
    /// Run once per display interval. Collect before delivery to avoid feedback
    /// loops and make the broadcast independent of plugin ordering.
    pub fn exchange(&mut self, source: Option<&mut Chain>) -> Result<Vec<Marker>> {
        let mut source = source;
        let mut messages = Vec::new();
        for (sender, instance) in source
            .iter_mut()
            .flat_map(|s| s.0.iter_mut())
            .chain(&mut self.0)
            .enumerate()
        {
            if let Some(publish) = instance.publish {
                for i in 0..8 {
                    let mut item = Message::default();
                    // SAFETY: the loaded instance and output storage outlive this synchronous call.
                    let rc = unsafe { publish(instance.state.as_ptr(), i, &mut item) };
                    if rc == 0 {
                        break;
                    }
                    ensure!(rc == 1, "Invalid plugin publisher result");
                    messages.push((sender, item));
                }
            }
        }
        let mut overlays = vec![];
        for (id, instance) in source
            .iter_mut()
            .flat_map(|s| s.0.iter_mut())
            .chain(&mut self.0)
            .enumerate()
        {
            if let Some(receive) = instance.receive {
                for (sender, message) in &messages {
                    if *sender != id {
                        // SAFETY: immutable message storage stays valid for this call.
                        ensure!(
                            unsafe { receive(instance.state.as_ptr(), *sender as u32, message) }
                                == 0,
                            "Plugin rejected message"
                        );
                    }
                }
            }
            if let Some(draw) = instance.draw {
                for i in 0..16 {
                    let mut item = Overlay::default();
                    // SAFETY: only this callback borrows item during the call.
                    let rc = unsafe { draw(instance.state.as_ptr(), i, &mut item) };
                    if rc == 0 {
                        break;
                    }
                    ensure!(rc == 1, "Invalid plugin overlay result");
                    item.text()?;
                    overlays.push(Marker {
                        item,
                        owner: id,
                        index: i,
                        movable: instance.move_marker.is_some(),
                    });
                }
            }
        }
        Ok(overlays)
    }

    pub fn move_marker(
        &mut self,
        source: Option<&mut Chain>,
        owner: usize,
        index: u32,
        offset: i32,
    ) -> Result<()> {
        ensure!(index < 16, "Invalid marker");
        let instance = source
            .into_iter()
            .flat_map(|s| s.0.iter_mut())
            .chain(&mut self.0)
            .nth(owner)
            .context("Plugin removed")?;
        let set = instance.move_marker.context("Read only marker")?;
        // SAFETY: callback uses only its own live instance and integer values.
        ensure!(
            unsafe { set(instance.state.as_ptr(), index, offset) } == 0,
            "Plugin refused marker"
        );
        Ok(())
    }
    pub fn plots(&mut self, source: Option<&mut Chain>) -> Result<Vec<(usize, Vec<f32>)>> {
        let mut plots = vec![];
        for (id, instance) in source
            .into_iter()
            .flat_map(|s| s.0.iter_mut())
            .chain(&mut self.0)
            .enumerate()
        {
            if let Some(plot) = instance.plot {
                let mut points = [0.; 512];
                // SAFETY: instance and buffer remain valid throughout the call.
                let count = unsafe {
                    plot(
                        instance.state.as_ptr(),
                        points.as_mut_ptr(),
                        points.len() as u32,
                    )
                };
                let values = points
                    .get(..usize::try_from(count)?)
                    .context("Plugin exceeded plot capacity")?;
                ensure!(values.iter().all(|v| v.is_finite()), "Invalid plot");
                if !values.is_empty() {
                    plots.push((id, values.to_vec()));
                }
            }
        }
        Ok(plots)
    }
    pub fn open(paths: &[String], rate: u32) -> Result<Self> {
        Self::load(paths, rate, false)
    }
    fn load(paths: &[String], rate: u32, source: bool) -> Result<Self> {
        ensure!(
            paths.len() <= crate::options::MAX_INSTANCES,
            "At most 32 DSP instances"
        );
        let mut list = vec![];
        for path in paths {
            validate_path(Path::new(path))?;
            // SAFETY: explicit local trust boundary documented in docs/plugins.md.
            // The versioned ABI owns its state and may not retain sample pointers.
            unsafe {
                let lib = Library::new(path)?;
                let create = *lib.get::<Create>(b"sdr_rs_create_v1\0")?;
                let process = lib.get::<Process>(b"sdr_rs_process_v1\0").ok().map(|f| *f);
                let audio = lib.get::<Audio>(b"sdr_rs_audio_v2\0").ok().map(|f| *f);
                let read = lib.get::<ReadIq>(b"sdr_rs_source_v1").ok().map(|f| *f);
                let sink = lib.get::<Sink>(b"sdr_rs_sink_v1").ok().map(|f| *f);
                let audio_sink = lib
                    .get::<AudioSink>(b"sdr_rs_audio_sink_v1")
                    .ok()
                    .map(|f| *f);
                let publish = lib.get::<Publish>(b"sdr_rs_publish_v1").ok().map(|p| *p);
                let receive = lib.get::<Receive>(b"sdr_rs_receive_v1").ok().map(|p| *p);
                let draw = lib.get::<Draw>(b"sdr_rs_overlay_v1").ok().map(|p| *p);
                let panel = lib.get::<Panel>(b"sdr_rs_panel_v1").ok().map(|f| *f);
                let set = lib.get::<Set>(b"sdr_rs_set_v1").ok().map(|f| *f);
                ensure!(
                    if source {
                        read.is_some()
                    } else {
                        process.is_some()
                            || audio.is_some()
                            || sink.is_some()
                            || audio_sink.is_some()
                            || publish.is_some()
                            || receive.is_some()
                            || draw.is_some()
                    },
                    "Plugin does not implement the selected role"
                );
                ensure!(
                    panel.is_none() || set.is_some(),
                    "Panel lacks parameter setter"
                );
                let destroy = *lib.get::<Destroy>(b"sdr_rs_destroy_v1\0")?;
                let state = NonNull::new(create(rate)).context("Plugin rejected input rate")?;
                let mut instance = Instance {
                    sink,
                    audio_sink,
                    read,
                    set,
                    set_text: lib.get::<SetText>(b"sdr_rs_set_text_v1").ok().map(|f| *f),
                    path: path.clone(),
                    panel: PanelInfo {
                        text: Default::default(),
                        index: if source { 0 } else { list.len() + 1 },
                        name: Path::new(path)
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        params: vec![],
                    },
                    state,
                    process,
                    audio,
                    destroy,
                    publish,
                    receive,
                    plot: lib.get::<Plot>(b"sdr_rs_plot_v1").ok().map(|p| *p),
                    move_marker: lib.get::<Move>(b"sdr_rs_marker_event_v1").ok().map(|p| *p),
                    draw,
                    _library: lib,
                };
                if let Some(panel) = panel {
                    for n in 0..=PANEL_ITEMS {
                        let mut param = Parameter {
                            label: [0; 48],
                            min: 0.,
                            max: 0.,
                            value: 0.,
                            toggle: 0,
                        };
                        let rc = panel(state.as_ptr(), n as u32, &mut param);
                        if rc == 0 {
                            break;
                        }
                        ensure!(rc == 1 && n < PANEL_ITEMS, "Invalid plugin panel length");
                        ensure!(param.valid(), "Invalid plugin panel parameter");
                        ensure!(
                            param.toggle != 7 || instance.set_text.is_some(),
                            "Plugin text field lacks setter"
                        );
                        instance.panel.params.push(param);
                    }
                }
                list.push(instance);
            }
        }
        Ok(Self(list))
    }
    pub(crate) fn set_text(&mut self, index: usize, n: usize, text: String) -> Result<()> {
        ensure!(
            text.len() <= MAX_TEXT_BYTES && !text.chars().any(char::is_control),
            "Invalid plugin text"
        );
        let i = self
            .0
            .iter_mut()
            .find(|i| i.panel.index == index)
            .context("Unknown plugin")?;
        ensure!(
            i.panel.params.get(n).is_some_and(|p| p.toggle == 7),
            "Unknown text field"
        );
        let setter = i.set_text.context("Missing text setter")?;
        // SAFETY: bytes are valid UTF-8 and borrowed for the synchronous call only.
        ensure!(
            unsafe { setter(i.state.as_ptr(), n as u32, text.as_ptr(), text.len()) } == 0,
            "Plugin rejected text"
        );
        i.panel.text.insert(n, text);
        Ok(())
    }
    // Prepare additions before moving state. Match duplicate paths by occurrence.
    pub(crate) fn prepare(
        &self,
        paths: &[String],
        rate: u32,
    ) -> Result<Vec<(String, Option<Self>)>> {
        ensure!(
            paths.len() <= crate::options::MAX_INSTANCES,
            "At most 32 DSP instances"
        );
        let mut available = self.0.iter().map(|i| i.path.as_str()).collect::<Vec<_>>();
        paths
            .iter()
            .map(|path| {
                let new = if let Some(n) = available.iter().position(|p| *p == path) {
                    available.remove(n);
                    None
                } else {
                    Some(Self::open(std::slice::from_ref(path), rate)?)
                };
                Ok((path.clone(), new))
            })
            .collect()
    }
    pub(crate) fn commit(&mut self, updates: Vec<(String, Option<Self>)>) {
        let mut next = vec![];
        for (path, new) in updates {
            let mut item = if let Some(mut loaded) = new {
                loaded.0.remove(0)
            } else {
                self.0.remove(
                    self.0
                        .iter()
                        .position(|i| i.path == path)
                        .expect("prepared library"),
                )
            };
            item.panel.index = next.len() + 1;
            next.push(item);
        }
        self.0 = next;
    }
    pub fn panels(&self) -> Vec<PanelInfo> {
        self.0
            .iter()
            .filter(|i| !i.panel.params.is_empty())
            .map(|i| i.panel.clone())
            .collect()
    }
    pub fn set(&mut self, index: usize, param: usize, value: f32) -> Result<()> {
        let i = self
            .0
            .iter_mut()
            .find(|i| i.panel.index == index)
            .context("Unknown plugin")?;
        let p = i.panel.params.get_mut(param).context("Unknown parameter")?;
        ensure!(p.toggle < 6, "Expected a numeric control");
        ensure!(
            Parameter { value, ..*p }.valid() && (p.toggle != 4 || value == 1.),
            "Invalid parameter"
        );
        let set = i.set.context("Missing setter")?;
        // SAFETY: parameter index and range were checked above. Only the DSP thread calls plugins.
        ensure!(
            unsafe { set(i.state.as_ptr(), param as u32, value) } == 0,
            "Plugin rejected parameter"
        );
        p.value = if p.toggle == 4 { 0. } else { value };
        Ok(())
    }
    pub(crate) fn audio(
        &mut self,
        frames: &mut [crate::dsp::Frame],
        channel: usize,
        hz: u64,
    ) -> Result<()> {
        for (idx, inst) in self.0.iter_mut().enumerate() {
            if let Some(write) = inst.audio_sink {
                // SAFETY: frame pairs are valid for this synchronous, read-only call.
                ensure!(
                    unsafe {
                        write(
                            inst.state.as_ptr(),
                            frames.as_ptr().cast(),
                            frames.len(),
                            channel,
                            hz,
                            crate::dsp::AUDIO_RATE,
                        )
                    } == 0,
                    "Audio sink {} failed",
                    idx + 1
                );
            }
            let Some(process) = inst.audio else { continue };
            // SAFETY: a Frame is two consecutive f32 values. Calls are synchronous and exclusive.
            let rc = unsafe {
                process(
                    inst.state.as_ptr(),
                    frames.as_mut_ptr().cast(),
                    frames.len(),
                    channel,
                    hz,
                    crate::dsp::AUDIO_RATE,
                )
            };
            ensure!(rc == 0, "Audio plugin {} returned {rc}", idx + 1);
            ensure!(
                frames
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && v.abs() <= 1e6),
                "Invalid audio plugin output"
            );
        }
        Ok(())
    }
    pub fn process(&mut self, samples: &mut [C], hz: u64) -> Result<()> {
        for (idx, inst) in self.0.iter_mut().enumerate() {
            if let Some(write) = inst.sink {
                // SAFETY: I/Q pairs remain valid until this synchronous sink returns.
                ensure!(
                    unsafe {
                        write(
                            inst.state.as_ptr(),
                            samples.as_ptr().cast(),
                            samples.len(),
                            hz,
                        )
                    } == 0,
                    "I/Q sink {} failed",
                    idx + 1
                );
            }
            let Some(process) = inst.process else {
                continue;
            };
            // SAFETY: Complex32 is repr(C) with two adjacent f32 values.
            let rc = unsafe {
                process(
                    inst.state.as_ptr(),
                    samples.as_mut_ptr().cast(),
                    samples.len(),
                    hz,
                )
            };
            ensure!(rc == 0, "Plugin {} returned {rc}", idx + 1);
            ensure!(
                samples.iter().all(|x| x.norm_sqr() <= 1e12),
                "Invalid plugin output"
            );
        }
        Ok(())
    }
}
#[test]
fn reject_relative_plugin() {
    assert!(Chain::open(&["untrusted".into()], 48000).is_err());
    let cfg: crate::options::Options =
        serde_json::from_str(r#"{"plugins":["/tmp/x.so"]}"#).unwrap();
    assert!(cfg.plugins.is_empty());
}

struct Input {
    chain: Chain,
    rate: u32,
    hz: u64,
}
pub(crate) fn input(path: &str, rate: u32, hz: u64) -> Result<Box<dyn crate::source::Source>> {
    crate::source::validate_rate(rate)?;
    Ok(Box::new(Input {
        chain: Chain::load(&[path.into()], rate, true)?,
        rate,
        hz,
    }))
}
impl crate::source::Source for Input {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        self.hz = hz;
        Ok(())
    }
    fn plugin_chain(&mut self) -> Option<&mut Chain> {
        Some(&mut self.chain)
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        let i = &self.chain.0[0];
        let read = i.read.context("Missing source")?;
        // SAFETY: the source is trusted and given space for dst.len() complex pairs.
        let n = unsafe {
            read(
                i.state.as_ptr(),
                dst.as_mut_ptr().cast(),
                dst.len(),
                self.hz,
            )
        };
        ensure!(n >= 0, "Plugin source failed ({n})");
        ensure!(n as usize <= dst.len(), "Invalid plugin source count {n}");
        ensure!(
            dst[..n as usize].iter().all(|v| v.norm_sqr() <= 1e12),
            "Invalid plugin samples"
        );
        Ok(n as usize)
    }
}

#[test]
fn plugin_controls_validate_and_dispatch() {
    let mut p = Parameter {
        label: [0; 48],
        min: 0.,
        max: 1.,
        value: 0.5,
        toggle: 1,
    };
    p.label[0] = b'A';
    assert!(!p.valid());
    p.value = 1.;
    assert!(p.valid());
    p.toggle = 2;
    assert!(p.valid());
    p.value = 0.25;
    assert!(!p.valid());
    p.toggle = 3;
    assert!(p.valid());
    p.toggle = 4;
    assert!(!p.valid());
    p.value = 0.;
    assert!(p.valid());
    p.toggle = 5;
    p.label[..5].copy_from_slice(b"A|B|C");
    assert!(p.valid());
    p.value = 0.5;
    assert!(!p.valid());
    p.value = 0.;
    p.max = 2.;
    assert!(!p.valid());
    p.toggle = 7;
    p.max = 1.;
    assert!(p.valid());
    p.max = f32::NAN;
    assert!(!p.valid());
    // Run the ABI round trip when the example was built for this profile.
    let Ok(path) = std::env::var("SDR_RS_TEST_RECEIVER") else {
        return;
    };
    let mut src = input(&path, 1024000, 99900000).unwrap();
    let mut samples = [C::ZERO; 128];
    assert_eq!(src.read(&mut samples).unwrap(), 128);
    assert!((samples[0].norm() - 0.5).abs() < 1e-6);
    let c = src.plugin_chain().unwrap();
    assert_eq!(c.panels()[0].params[0].name(), "Amplitude");
    for (id, n, v) in [
        (1, 0, 1.),
        (0, 2, 0.),
        (0, 0, f32::NAN),
        (0, 1, 0.5),
        (0, 0, 1.1),
    ] {
        assert!(c.set(id, n, v).is_err());
    }
    c.set(0, 0, 0.25).unwrap();
    src.read(&mut samples).unwrap();
    assert!(samples.iter().all(|v| (v.norm() - 0.25).abs() < 1e-6));
    src.plugin_chain().unwrap().set(0, 1, 0.).unwrap();
    src.read(&mut samples).unwrap();
    assert!(samples.iter().all(|v| *v == C::ZERO));
    let mut out = Chain::open(&[path], 1024000).unwrap();
    let marks = out.exchange(src.plugin_chain()).unwrap();
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[0].text().unwrap(), "Peer 0.50");
    assert_eq!(marks[1].text().unwrap(), "Peer 0.25");
    assert_eq!(marks[1].offset, 1000);
    assert!(marks[1].movable);
    out.move_marker(src.plugin_chain(), 1, 0, -4000).unwrap();
    let marks = out.exchange(src.plugin_chain()).unwrap();
    assert_eq!((marks[0].offset, marks[1].offset), (1000, -4000));
    assert!(out.move_marker(src.plugin_chain(), 1, 16, 1).is_err());
    assert_eq!(out.plots(src.plugin_chain()).unwrap().len(), 2);

    out.process(&mut samples, 99900000).unwrap();
    out.audio(&mut [[0., 0.]], 1, 99900000).unwrap();
    samples[0].re = f32::NAN;
    assert!(out.process(&mut samples, 99900000).is_err());
}

#[test]
fn reject_invalid_overlay_labels() {
    let mut mark = Overlay::default();
    mark.label[0] = 255;
    assert!(mark.text().is_err());
    mark.label[0] = 10;
    assert!(mark.text().is_err());
    mark.label = [b'A'; 32];
    assert_eq!(mark.text().unwrap().len(), 32);
}

#[test]
fn updates_reuse_per_instance_state() -> Result<()> {
    let Ok(path) = std::env::var("SDR_RS_TEST_FILTER") else {
        return Ok(());
    };
    let mut chain = Chain::open(std::slice::from_ref(&path), 1024000)?;
    let first = chain.0[0].state;
    let changes = chain.prepare(&[path.clone(), path.clone()], 1024000)?;
    chain.commit(changes);
    assert_eq!(chain.0[0].state, first);
    assert_ne!(chain.0[1].state, first);
    assert!(
        chain
            .prepare(&[path.clone(), "relative".into()], 1024000)
            .is_err()
    );
    assert_eq!(chain.0.len(), 2);
    let changes = chain.prepare(&[path], 1024000)?;
    chain.commit(changes);
    assert_eq!(chain.0[0].state, first);
    assert_eq!(chain.0.len(), 1);
    Ok(())
}
