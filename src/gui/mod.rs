//! Shared desktop and Android front end.
mod profile;
pub use profile::import_profile;
mod assets;
mod bookmarks;
mod controls;
mod devices;
mod field;
mod instances;
mod module_view;
mod orbit;
mod picker;
#[cfg(not(target_os = "android"))]
mod pictures;
mod planner;
mod preview;
mod remote;
mod scope;
#[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
mod soapy;
mod tools;
mod traffic;
use crate::{
    dsp::{Mode, Vfo},
    engine::{Control, Event, RunOptions, Session, Settings, select_frequency, tunable},
    scan::ScanRange,
    sink::Paths,
    source::{Format, Input},
};
use eframe::egui::{self, Color32, RichText, vec2};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

const BG: Color32 = Color32::from_rgb(10, 18, 28);
const PANEL: Color32 = Color32::from_rgb(19, 30, 43);
const MINT: Color32 = Color32::from_rgb(96, 238, 197);
const AMBER: Color32 = Color32::from_rgb(255, 183, 96);
fn ink(ui: &egui::Ui, c: Color32) -> Color32 {
    if ui.visuals().dark_mode {
        return c;
    }
    let [r, g, b, _] = c.to_array();
    if u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b) < 1150 {
        return c;
    }
    Color32::from_rgb(r / 2, g / 2, b / 2)
}
fn auto_color(i: usize) -> [u8; 3] {
    let hue = (i as f32 * 0.618034 + 0.46).fract();
    let [r, g, b, _] = Color32::from(egui::ecolor::Hsva::new(hue, 0.74, 0.96, 1.)).to_array();
    [r, g, b]
}
fn channel_color(i: usize) -> [u8; 3] {
    let [r, g, b, _] = color(i).to_array();
    [r, g, b]
}
fn sync_colors(colors: &mut Vec<[u8; 3]>, channels: usize) {
    colors.truncate(channels);
    colors.extend((colors.len()..channels).map(channel_color));
}
fn color(i: usize) -> Color32 {
    [
        MINT,
        AMBER,
        Color32::LIGHT_BLUE,
        Color32::LIGHT_RED,
        Color32::KHAKI,
        Color32::LIGHT_GREEN,
        Color32::LIGHT_YELLOW,
        Color32::from_rgb(202, 158, 245),
    ][i % 8]
}

#[cfg(not(target_os = "android"))]
pub fn desktop() -> anyhow::Result<()> {
    let dir = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .unwrap_or_default()
        .join("sdr-rs");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!(
                "../../assets/receiver-256.png"
            ))?)
            .with_inner_size([1240., 780.])
            .with_min_inner_size([360., 420.]),
        ..Default::default()
    };
    launch(options, dir).map_err(|e| anyhow::anyhow!("{e}"))
}
pub fn launch(options: eframe::NativeOptions, dir: PathBuf) -> eframe::Result {
    #[cfg(all(target_os = "android", feature = "rtl"))]
    let activity = options
        .android_app
        .clone()
        .expect("android_main supplies the activity");
    eframe::run_native(
        "sdr-rs",
        options,
        Box::new(move |cc| {
            Ok(Box::new(Radio::new(
                &cc.egui_ctx,
                dir,
                #[cfg(all(target_os = "android", feature = "rtl"))]
                activity,
            )))
        }),
    )
}
#[derive(Clone, Serialize, Deserialize)]
struct Bookmark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<DecoderPreset>,
    name: String,
    hz: u64,
    mode: Mode,
    bw: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    #[serde(skip)]
    import_notes: Vec<String>,
    groups: std::collections::BTreeMap<String, String>,
    group_name: String,
    group_text: String,
    instances: instances::Manager,
    receivers: devices::Profiles,
    theme: u8,
    resource_dir: String,
    places: std::collections::BTreeMap<String, (f64, f64)>,
    watch_ids: Vec<String>,
    runways: String,
    stamps: bool,
    band_colors: std::collections::BTreeMap<String, [u8; 4]>,
    digit_tuning: bool,
    colors: Vec<[u8; 3]>,
    center_mode: bool,
    detect_center: bool,
    converters: std::collections::BTreeMap<String, i64>,
    scale: f32,
    decay: f32,
    menu_width: f32,
    show_menu: bool,
    lock_menu: bool,
    station_overlay: bool,
    instance_order: Vec<String>,
    instance_open: std::collections::BTreeMap<String, bool>,
    separate_panels: bool,
    separate_companion: bool,
    band_pos: u8,
    order: Vec<usize>,
    open: [bool; 9],
    settings: Settings,
    step: i32,
    plan: usize,
    palette: usize,
    floor: f32,
    range: f32,
    zoom: f32,
    split: f32,
    smoothing: f32,
    hold: bool,
    snr_response: f32,
    waterfall: bool,
    long_history: bool,
    full_waterfall_update: bool,
    waterfall_stride: usize,
    library: bookmarks::Library,
    #[serde(skip_serializing)]
    bookmarks: Vec<Bookmark>,
    scan_db: f32,
    scan_range: ScanRange,
    lockouts: std::collections::BTreeSet<u64>,
    peak_snap: bool,
    #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
    background: bool,
    replay: crate::replay::Config,
    jobs: Vec<crate::schedule::Job>,
    record_dir: String,
    record_template: String,
    record_baseband: bool,
    record_utc: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: 0,
            import_notes: vec![],
            groups: Default::default(),
            group_name: String::new(),
            group_text: String::new(),
            instances: Default::default(),
            receivers: Default::default(),
            resource_dir: String::new(),
            band_colors: Default::default(),
            places: Default::default(),
            watch_ids: vec![],
            runways: String::new(),
            stamps: false,
            digit_tuning: false,
            colors: vec![channel_color(0)],
            center_mode: false,
            detect_center: true,
            converters: Default::default(),
            scale: 1.,
            decay: 8.,
            menu_width: 294.,
            show_menu: !cfg!(target_os = "android"),
            lock_menu: cfg!(target_os = "android"),
            station_overlay: true,
            instance_order: vec![],
            instance_open: Default::default(),
            separate_panels: false,
            separate_companion: false,
            band_pos: 0,
            order: (0..9).collect(),
            open: [true, true, true, false, false, false, false, false, false],
            settings: Settings::default(),
            step: 1000,
            plan: 7,
            palette: 10,
            floor: -90.,
            range: 90.,
            zoom: 1.,
            split: 0.45,
            smoothing: 0.5,
            hold: false,
            snr_response: 0.2,
            waterfall: true,
            long_history: false,
            full_waterfall_update: true,
            waterfall_stride: 1,
            library: Default::default(),
            bookmarks: vec![],
            scan_db: -45.,
            scan_range: ScanRange::default(),
            lockouts: Default::default(),
            peak_snap: false,
            #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
            background: false,
            replay: Default::default(),
            jobs: vec![],
            record_dir: ".".into(),
            record_template: "{kind}_{hz}_{date}_{time}_{ms}.wav".into(),
            record_baseband: false,
            record_utc: false,
        }
    }
}
struct Radio {
    clip: crate::replay::Window,
    temporary: std::collections::BTreeSet<u64>,
    hold: bool,
    weather: bool,
    last_manual: std::collections::BTreeMap<usize, u64>,
    drag_saved: bool,
    tools: tools::Tools,
    assistance: Vec<(f32, String)>,
    draft_job: crate::schedule::Job,
    armed: bool,
    stream_status: std::collections::BTreeMap<usize, &'static str>,
    overlays: Vec<crate::plugins::Marker>,
    plots: Vec<(usize, Vec<f32>)>,
    buffering: Vec<usize>,
    return_status: String,
    monitor_rates: Vec<Option<u32>>,
    refresh: Option<(std::time::Instant, u32, f32, u64)>,
    companion_config: (Vec<String>, String),
    rigs: (bool, bool),
    spy: Option<(String, crate::spyserver::Capabilities)>,
    spy_probe: Option<(
        String,
        std::thread::JoinHandle<anyhow::Result<crate::spyserver::Capabilities>>,
    )>,
    view: Option<module_view::View>,
    live_streams: std::collections::BTreeSet<usize>,
    primary_draft: Option<crate::stream::Primary>,
    primary_pending: bool,
    stream_drafts: Vec<crate::stream::Route>,
    #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
    soapy: soapy::Picker,
    #[cfg(feature = "audio")]
    pa_devices: Vec<(i32, String)>,
    #[cfg(all(target_os = "android", feature = "rtl"))]
    usb: crate::android_usb::Access,
    layout_epoch: u64,
    boards: std::collections::BTreeMap<usize, traffic::Display>,
    full_board: Option<usize>,
    reduced_spectrum: bool,
    band: crate::traffic::Band,
    band_minutes: u32,
    decoded: std::collections::BTreeMap<usize, String>,
    preview: std::collections::BTreeMap<usize, preview::Preview>,
    profile_path: String,
    profile_preview: Option<Box<Preferences>>,
    profile_undo: Option<(Box<Preferences>, usize)>,
    rig_stopped: bool,
    idle_rig: Option<(String, crate::rig::Rig)>,
    panels: Vec<crate::plugins::PanelInfo>,
    plugin_path: String,
    converter_name: String,
    prefs: Preferences,
    dir: PathBuf,
    session: Option<Session>,
    rate: u32,
    active: usize,
    menu: Option<Vec<crate::remote::Widget>>,
    preparing: bool,
    #[cfg(all(feature = "audio", not(target_os = "android")))]
    inputs: Option<(Vec<String>, String, Vec<u32>)>,
    devices: Vec<String>,
    device_refresh: Option<Instant>,
    discover: crate::native::discover::Picker,
    details: Vec<Option<crate::rds::Details>>,
    rds_symbols: Vec<Vec<f32>>,
    monitors: Vec<crate::decoder::Live>,
    meters: Vec<crate::sink::Meter>,
    throughput: f64,
    levels: Vec<f32>,
    stations: Vec<Option<String>>,
    tones: Vec<Option<u16>>,
    scanning_range: bool,
    device_menu: Option<(String, String, u8, crate::remote::DeviceMenu)>,
    rsp_model: Option<u8>,
    confirm_bias: bool,
    #[cfg(all(feature = "audio", not(target_os = "android")))]
    outputs: Vec<String>,
    #[cfg(all(feature = "audio", not(target_os = "android")))]
    rates: Option<(String, Vec<u32>)>,
    samples: u64,
    note: String,
    scope: scope::Scope,
    themes: Vec<assets::Theme>,
    plans: Vec<assets::Plan>,
    palettes: Vec<assets::Palette>,
    recording: Paths,
    scan: Option<(usize, Instant)>,
    name: String,
    deleting: bool,
    list_path: String,
    show_controls: bool,
    resizing: bool,
    #[cfg(test)]
    transport_test: Vec<egui::Rect>,
    #[cfg(test)]
    headings: std::collections::BTreeMap<usize, egui::Rect>,
    dragging_panel: Option<usize>,
    scan_state: Option<(u64, &'static str)>,
    stopping: bool,
}
fn style(ctx: &egui::Context, theme: u8, themes: &[assets::Theme]) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = PANEL;
    style.visuals.window_fill = PANEL;
    style.visuals.extreme_bg_color = BG;
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(35, 51, 68);
    style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(35, 51, 68);
    style.visuals.selection.bg_fill = Color32::from_rgb(20, 95, 97);
    style.visuals.override_text_color = Some(Color32::from_rgb(212, 224, 236));
    style.spacing.item_spacing = vec2(7., 7.);
    style.spacing.button_padding = vec2(9., 5.);
    style.spacing.interact_size.y = if cfg!(target_os = "android") {
        32.
    } else {
        25.
    };
    match theme {
        1 | 2 => {
            let light = theme == 1;
            let mut v = if light {
                egui::Visuals::light()
            } else {
                egui::Visuals::dark()
            };
            v.panel_fill = if light {
                Color32::from_rgb(240, 245, 249)
            } else {
                Color32::from_rgb(8, 12, 16)
            };
            v.window_fill = v.panel_fill;
            v.extreme_bg_color = if light {
                Color32::WHITE
            } else {
                Color32::from_rgb(2, 4, 7)
            };
            v.override_text_color = Some(if light {
                Color32::from_rgb(23, 39, 55)
            } else {
                Color32::from_rgb(221, 229, 236)
            });
            v.selection.bg_fill = if light {
                Color32::from_rgb(158, 224, 214)
            } else {
                Color32::from_rgb(11, 73, 67)
            };
            let control = if light {
                Color32::from_rgb(219, 230, 239)
            } else {
                Color32::from_rgb(23, 30, 37)
            };
            v.widgets.inactive.bg_fill = control;
            v.widgets.inactive.weak_bg_fill = control;
            style.visuals = v;
        }
        3 => {
            style.visuals.extreme_bg_color = Color32::BLACK;
            style.visuals.panel_fill = Color32::BLACK;
            style.visuals.window_fill = Color32::BLACK;
            style.visuals.override_text_color = Some(Color32::WHITE);
            style.visuals.selection.bg_fill = Color32::from_rgb(90, 52, 0);
        }
        _ => {}
    }
    if let Some(t) = usize::from(theme)
        .checked_sub(4)
        .and_then(|i| themes.get(i))
    {
        t.apply(&mut style.visuals);
    }
    ctx.set_style(style);
}
fn tune_bookmark(
    t: &mut crate::engine::Tuning,
    index: usize,
    b: &Bookmark,
    rate: u32,
    can: bool,
    center: bool,
) -> bool {
    if index >= t.vfos.len() || !(b.mode.min_bandwidth()..=b.mode.max_bandwidth()).contains(&b.bw) {
        return false;
    }
    let old = t.vfos[index].clone();
    let old_center = t.center;
    t.vfos[index].set_mode(b.mode);
    t.vfos[index].bandwidth = b.bw;
    t.vfos[index].sync_raw_width();
    if center && can {
        t.center = b.hz;
    }
    if select_frequency(t, index, b.hz, rate, can) {
        return true;
    }
    t.vfos[index] = old;
    t.center = old_center;
    false
}
#[derive(Clone, Serialize, Deserialize)]
struct DecoderPreset {
    decoder: crate::decoder::Kind,
    rate: u32,
    gain: Option<f32>,
    decimate: u32,
    dcs: Option<i16>,
    ctcss: Option<u16>,
}
impl DecoderPreset {
    fn capture(s: &Settings, index: usize) -> Self {
        let x = &s.extra;
        let decoder = if !x.decoder_disabled && x.decoder_vfo == index + 1 {
            x.decoder
        } else {
            crate::decoder::Kind::Off
        };
        let v = &s.tuning.vfos[index];
        Self {
            decoder,
            rate: s.source.rate,
            gain: s.source.gain,
            decimate: x.decimate,
            dcs: v.dcs,
            ctcss: v.ctcss,
        }
    }
}
impl Bookmark {
    fn restore(&self, s: &mut Settings, index: usize) -> anyhow::Result<u32> {
        let d = self
            .preset
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing preset"))?;
        let mut next = s.clone();
        let x = &mut next.extra;
        crate::source::validate_rate(d.rate)?;
        anyhow::ensure!(d.gain.is_none_or(f32::is_finite), "Invalid receiver gain");
        if d.decoder == crate::decoder::Kind::AisDual {
            anyhow::ensure!(
                crate::decoder::ais_shift(self.hz).is_some(),
                "Dual AIS requires 161.975 or 162.025 MHz"
            );
        }
        anyhow::ensure!(
            d.decimate.is_power_of_two() && d.decimate <= 64,
            "Invalid decimation"
        );
        let rate = d.rate / d.decimate;
        let ads = matches!(
            d.decoder,
            crate::decoder::Kind::Adsb | crate::decoder::Kind::Uat
        );
        anyhow::ensure!(
            d.decoder != crate::decoder::Kind::Uat || rate >= 2_083_334,
            "UAT needs at least 2083334 samples/s"
        );
        anyhow::ensure!(!ads || rate >= 2000000, "ADS-B needs 2 MS/s");
        anyhow::ensure!(
            tune_bookmark(&mut next.tuning, index, self, rate, true, ads),
            "Invalid bookmark"
        );
        next.source.rate = d.rate;
        next.source.center = next.tuning.center;
        next.source.gain = d.gain;
        let v = &mut next.tuning.vfos[index];
        v.dcs = d.dcs;
        v.ctcss = d.ctcss;
        x.decimate = d.decimate;
        if x.decoder != d.decoder {
            x.decoder_out.clear();
        }
        x.decoder = d.decoder;
        x.decoder_vfo = index + 1;
        x.decoder_disabled = false;
        next.validate()?;
        *s = next;
        Ok(rate)
    }

    fn tune_error(&self) -> String {
        if (self.mode.min_bandwidth()..=self.mode.max_bandwidth()).contains(&self.bw) {
            "Bookmark is outside this input's passband".into()
        } else {
            format!(
                "Edit this bookmark. {:?} needs a bandwidth of {} to {} Hz",
                self.mode,
                self.mode.min_bandwidth(),
                self.mode.max_bandwidth()
            )
        }
    }
}
impl Radio {
    fn new(
        ctx: &egui::Context,
        dir: PathBuf,
        #[cfg(all(target_os = "android", feature = "rtl"))] activity: android_activity::AndroidApp,
    ) -> Self {
        let (mut plans, mut palettes) = assets::load();
        let prefs_file = dir.join("receiver.json");
        #[cfg(not(target_os = "android"))]
        let prefs_file = if !prefs_file.exists() {
            // When upgrading, import the previous session without changing the old file.
            dir.with_file_name("sdrpp-rs").join("receiver.json")
        } else {
            prefs_file
        };
        let mut prefs: Preferences = fs::read(&prefs_file)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .filter(|p: &Preferences| p.settings.validate_saved().is_ok())
            .unwrap_or_default();
        #[cfg(target_os = "macos")]
        if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
            && prefs.record_dir == "."
            && let Some(home) = std::env::var_os("HOME")
        {
            let recordings = PathBuf::from(home).join("Documents").join("Recordings");
            if fs::create_dir_all(&recordings).is_ok() {
                prefs.record_dir = recordings.to_string_lossy().into_owned();
            }
        }
        if cfg!(target_os = "android") && prefs.record_dir == "." {
            prefs.record_dir = dir.to_string_lossy().into_owned();
        }
        profile::normalize(&mut prefs.order);
        prefs.floor = prefs.floor.clamp(-160., -10.);
        prefs.range = prefs.range.clamp(10., -prefs.floor);
        prefs.scale = prefs.scale.clamp(0.75, 4.);
        prefs.menu_width = prefs.menu_width.clamp(240., 16384.);
        ctx.set_zoom_factor(prefs.scale);
        sync_colors(&mut prefs.colors, prefs.settings.tuning.vfos.len());
        prefs.library.migrate(&mut prefs.bookmarks);
        let mut themes = vec![];
        if !prefs.resource_dir.is_empty()
            && let Ok(mut r) = assets::read_dir(std::path::Path::new(&prefs.resource_dir))
        {
            plans.append(&mut r.plans);
            palettes.append(&mut r.palettes);
            themes = r.themes;
        }
        if prefs.theme as usize >= themes.len() + 4 {
            prefs.theme = 0;
        }
        prefs.plan = prefs.plan.min(plans.len() - 1);
        prefs.palette = prefs.palette.min(palettes.len() - 1);
        prefs.zoom = prefs.zoom.clamp(1., 50000.);
        style(ctx, prefs.theme, &themes);
        prefs.step = prefs.step.clamp(1, 1000000);
        let dir_has_config = prefs_file.is_file();
        let demo = prefs.settings.source.kind == Input::Demo;
        let show_controls = prefs.show_menu;
        let mut radio = Self {
            #[cfg(all(target_os = "android", feature = "rtl"))]
            usb: crate::android_usb::Access::new(activity),
            layout_epoch: 0,
            boards: Default::default(),
            full_board: None,
            reduced_spectrum: false,
            band: Default::default(),
            band_minutes: 5,
            decoded: Default::default(),
            preview: Default::default(),
            profile_path: String::new(),
            draft_job: Default::default(),
            armed: false,
            profile_preview: None,
            profile_undo: None,
            rig_stopped: false,
            idle_rig: None,
            view: None,
            panels: vec![],
            spy: None,
            spy_probe: None,
            rigs: (false, false),
            plugin_path: String::new(),
            converter_name: String::new(),
            rate: (prefs.settings.source.rate / prefs.settings.extra.decimate)
                .clamp(8000, crate::source::MAX_IQ_RATE),
            prefs,
            dir,
            session: None,
            active: 0,
            menu: None,
            preparing: false,
            #[cfg(all(feature = "audio", not(target_os = "android")))]
            inputs: None,
            devices: vec![],
            stream_status: Default::default(),
            overlays: vec![],
            plots: vec![],
            buffering: vec![],
            return_status: String::new(),
            monitor_rates: vec![],
            refresh: None,
            companion_config: Default::default(),
            live_streams: Default::default(),
            primary_draft: None,
            primary_pending: false,
            stream_drafts: Vec::new(),
            #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
            soapy: Default::default(),
            device_refresh: None,
            discover: Default::default(),
            details: vec![],
            monitors: vec![],
            meters: vec![],
            throughput: 0.,
            levels: vec![],
            stations: vec![],
            tools: Default::default(),
            assistance: vec![],
            tones: vec![],
            clip: Default::default(),
            temporary: Default::default(),
            hold: false,
            weather: false,
            last_manual: Default::default(),
            drag_saved: false,
            scanning_range: false,
            device_menu: None,
            rsp_model: None,
            confirm_bias: false,
            #[cfg(all(feature = "audio", not(target_os = "android")))]
            outputs: vec![],
            #[cfg(all(feature = "audio", not(target_os = "android")))]
            rates: None,
            #[cfg(feature = "audio")]
            pa_devices: vec![],
            samples: 0,
            note: String::new(),
            scope: Default::default(),
            rds_symbols: vec![],
            themes,
            plans,
            palettes,
            recording: Paths::default(),
            scan: None,
            name: String::new(),
            deleting: false,
            list_path: "stations.json".into(),
            #[cfg(test)]
            transport_test: vec![],
            #[cfg(test)]
            headings: Default::default(),
            show_controls,
            resizing: false,
            dragging_panel: None,
            scan_state: None,
            stopping: false,
        };
        if demo {
            // A new installation opens on a live test signal with no sound or external I/O.
            let s = &radio.prefs.settings;
            if s.udp_audio.is_empty()
                && s.udp_iq.is_empty()
                && s.tcp_audio.address.is_empty()
                && s.tcp_iq.address.is_empty()
                && s.rigctl.is_empty()
                && s.extra.idle_safe()
                && radio.prefs.instances.empty()
                && (!dir_has_config || !s.audio)
            {
                radio.prefs.settings.audio = false;
                radio.start();
            }
        }
        radio
    }
    fn store(&mut self) {
        self.prefs.show_menu = self.show_controls;
        self.prefs
            .receivers
            .remember(&self.prefs.settings.source, &self.devices);
        let path = self.dir.join("receiver.json");
        let result = (|| -> anyhow::Result<()> {
            fs::create_dir_all(&self.dir)?;
            let tmp = path.with_extension("tmp");
            fs::write(&tmp, serde_json::to_vec_pretty(&self.prefs)?)?;
            fs::rename(tmp, path)?;
            Ok(())
        })();
        if let Err(e) = result {
            self.note = format!("Cannot save settings ({e})");
        }
    }
    fn waiting_usb(&self) -> bool {
        #[cfg(all(target_os = "android", feature = "rtl"))]
        return self.usb.waiting();
        #[cfg(not(all(target_os = "android", feature = "rtl")))]
        false
    }
    fn start(&mut self) {
        self.tools.retry = None;
        let config = &self.prefs.settings.source;
        #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
        if config.kind == Input::Soapy && self.soapy.busy() {
            self.note = "Wait for SoapySDR discovery".into();
            return;
        }
        if config.kind == Input::Native && self.discover.busy(&config.address) {
            self.note = "Receiver detection in progress. Press Start when it finishes.".into();
            return;
        }
        if !self.waiting_usb() {
            self.tools.reset();
            self.scope = Default::default();
            self.samples = 0;
            self.decoded.clear();
            for d in self.boards.values_mut() {
                d.restart();
            }
            self.full_board = None;
            self.band.0.clear();
            self.tools.monitor.reset();
            self.tools.audio_ms = 0;
            self.preview.clear();
            self.levels.clear();
            self.details.clear();
            self.stations.clear();
            self.tones.clear();
        }
        #[cfg(all(target_os = "android", feature = "rtl"))]
        let source = &self.prefs.settings.source;
        #[cfg(all(target_os = "android", feature = "rtl"))]
        let usb = if let Some(family) = match source.kind {
            Input::Rtl => Some(0),
            Input::Native => crate::native::family(&source.address),
            _ => None,
        } {
            match self.usb.step(source.device, family) {
                Ok(Some(fd)) => Some(fd),
                Ok(None) => {
                    self.note = "Waiting for USB permission…".into();
                    return;
                }
                Err(e) => {
                    self.note = format!("{e:#}");
                    return;
                }
            }
        } else {
            None
        };
        self.prefs.settings.source.center = self.prefs.settings.tuning.center;
        if self.prefs.settings.source.kind == Input::Native {
            self.prefs.settings.source.remote_setup =
                crate::native::hosted(&self.prefs.settings.source.address);
        }
        self.store();
        self.stopping = false;
        self.note = "Opening source…".into();
        self.menu = None;
        self.preparing = (self.prefs.settings.source.kind == Input::Sdrpp
            || (self.prefs.settings.source.kind == Input::Native
                && crate::native::hosted(&self.prefs.settings.source.address)))
            && self.prefs.settings.source.remote_setup;
        let mut settings = self.prefs.settings.clone();
        if let Some((file, ms)) = self.tools.jump.take()
            && settings.source.kind == Input::Wav
            && file == std::path::Path::new(&settings.source.address)
        {
            settings.source.wav_start_ms = ms;
        }
        self.prefs.instances.apply(&mut settings.extra);
        if !self.prefs.separate_companion
            && !settings.extra.sdrpp_plugins.is_empty()
            && crate::native::host::panel_path().is_some()
        {
            match module_view::View::listen() {
                Ok((view, port)) => {
                    self.view = Some(view);
                    settings.extra.view_port = Some(port);
                }
                Err(e) => self.note = format!("Cannot embed modules ({e})"),
            }
        }
        self.companion_config = (
            settings.extra.sdrpp_plugins.clone(),
            settings.extra.sdrpp_return.clone(),
        );
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        let background = if self.prefs.background {
            match self.usb.foreground(settings.audio, usb.is_some()) {
                Ok(bg) => Some(bg),
                Err(e) => {
                    self.armed = false;
                    self.note = e.to_string();
                    return;
                }
            }
        } else {
            None
        };
        self.session = Some(Session::with_listener(
            settings,
            RunOptions {
                realtime: true,
                #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
                background,
                #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
                folder: self.usb.folder(&self.prefs.record_dir),
                #[cfg(all(target_os = "android", feature = "rtl"))]
                usb,
                ..Default::default()
            },
            self.idle_rig
                .take()
                .filter(|(addr, _)| addr == &self.prefs.settings.rigctl)
                .map(|(_, r)| r),
        ));
        self.send(Control::Replay(self.prefs.replay));
        if self.armed {
            self.send(Control::Schedule(
                self.prefs.jobs.clone(),
                self.prefs.record_dir.clone().into(),
            ));
        }
    }
    fn stop(&mut self) {
        self.tools.retry = None;
        self.armed = false;
        #[cfg(all(target_os = "android", feature = "rtl"))]
        if self.usb.waiting() {
            self.usb.cancel();
            self.note = "USB request cancelled".into();
            return;
        }
        self.confirm_bias = false;
        self.scanning_range = false;
        self.send(Control::Stop);
        self.stopping = true;
        self.scan = None;
    }
    fn send(&self, cmd: Control) {
        if let Some(session) = &self.session {
            let _ = session.commands.send(cmd);
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
        if self.session.is_none()
            && let Ok(file) = self.usb.documents(0)
            && !file.is_empty()
        {
            if file == "pending" {
                ctx.request_repaint_after(Duration::from_millis(150));
            } else {
                if self.prefs.detect_center
                    && let Some(hz) = crate::source::recording_center(&file)
                {
                    self.prefs.settings.tuning.center = hz;
                }
                self.prefs.settings.source.kind = Input::Wav;
                self.prefs.settings.source.address = file;
                self.note = "Imported I/Q WAV".into();
                ctx.request_repaint();
            }
        }
        #[cfg(all(target_os = "android", feature = "rtl"))]
        if self.usb.waiting() {
            self.start();
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        let Some(s) = &self.session else {
            // Never carry a failed or cancelled start into a future manual/rig start.
            if !self.waiting_usb() {
                self.armed = false;
            }
            self.rate = (self.prefs.settings.source.rate / self.prefs.settings.extra.decimate)
                .clamp(8000, crate::source::MAX_IQ_RATE);
            if self
                .idle_rig
                .as_ref()
                .is_some_and(|(addr, _)| addr != &self.prefs.settings.rigctl)
            {
                self.idle_rig = None;
            }
            if let Some((_, r)) = &mut self.idle_rig {
                ctx.request_repaint_after(Duration::from_millis(30));
                let settings = &mut self.prefs.settings;
                let mut stopped = true;
                r.idle_permissions(&settings.extra);
                r.poll(
                    &mut settings.tuning,
                    self.rate,
                    tunable(settings.source.kind) || settings.extra.rig_if != 0,
                    crate::rig::Target::Meteor(None),
                    "",
                    &mut stopped,
                );
                if !stopped {
                    self.start();
                }
            }
            return;
        };
        let mut ended = false;
        for e in s.events.try_iter() {
            match e {
                Event::Occupancy(o) => self.band.add(o),
                Event::Decoded(u) => {
                    if let Some(data) = u.traffic {
                        let panel = self.boards.entry(u.instance).or_default();
                        if panel.view.watch != self.prefs.watch_ids {
                            panel.view.watch.clone_from(&self.prefs.watch_ids);
                        }
                        if panel.view.runways != self.prefs.runways {
                            panel.view.runways.clone_from(&self.prefs.runways);
                        }
                        panel.board.ingest(data);
                    } else {
                        self.boards.remove(&u.instance);
                    }
                    let id = u.instance;
                    if !u.message.is_empty() || !self.decoded.contains_key(&id) {
                        self.decoded.insert(id, u.message);
                    }
                    if let Some((size, data)) = u.image {
                        self.preview
                            .entry(id)
                            .or_default()
                            .update(ctx, id, size, data);
                    } else if self.decoded[&id].starts_with("0 tracked") {
                        self.preview.remove(&id);
                    }
                }
                Event::Menu(menu) => {
                    self.menu = Some(menu);
                }
                Event::RspModel(model) => self.rsp_model = Some(model),
                Event::Spy(info) => {
                    self.spy = Some((self.prefs.settings.source.address.clone(), info))
                }
                Event::RigPower(on) => self.rig_stopped = !on,
                Event::Rig(a, b) => self.rigs = (a, b),
                Event::Panels(p) => self.panels = p,
                Event::SpeakerRate(name, hz) => {
                    let map = &mut self.prefs.settings.extra.speaker_rates;
                    if let Some(rate) = hz {
                        map.insert(name, rate);
                    } else {
                        map.remove(&name);
                    }
                }
                Event::Primary(applied) => {
                    applied.save(&mut self.prefs.settings);
                    self.primary_pending = false;
                    self.primary_draft = None;
                }
                Event::Stream(id, applied) => {
                    // A rejected change reports the still-active configuration.
                    if let Some(saved) = self.prefs.settings.extra.streams.get_mut(id) {
                        if let Some(route) = applied {
                            *saved = route;
                            self.live_streams.insert(id);
                        } else {
                            saved.paused = true;
                            self.live_streams.remove(&id);
                        }
                    }
                }
                Event::Started(rate) => {
                    self.stream_drafts
                        .clone_from(&self.prefs.settings.extra.streams);
                    self.live_streams = self
                        .prefs
                        .settings
                        .extra
                        .streams
                        .iter()
                        .enumerate()
                        .filter_map(|(i, r)| {
                            (!r.paused && !r.output.address.trim().is_empty()).then_some(i)
                        })
                        .collect();
                    self.preparing = false;
                    self.rate = rate;
                    self.prefs.settings.source.rate = rate * self.prefs.settings.extra.decimate;
                    if self.note.starts_with("Opening") {
                        self.note.clear();
                    }
                }
                Event::HardwareRestored(cfg) => {
                    self.prefs.settings.source = *cfg;
                }
                Event::ScanStopped => self.scanning_range = false,
                Event::Recording(paths) => self.recording = paths,
                #[cfg(all(target_os = "android", feature = "gui", feature = "rtl"))]
                Event::BackgroundAudio(on) => self.prefs.settings.audio = on,
                Event::ReplaySaved(Ok(path)) => self.note = format!("Saved {}", path.display()),
                Event::ReplaySaved(Err(w)) | Event::Warning(w) => self.note = w,
                Event::Remote(t) => {
                    self.active = self.active.min(t.vfos.len() - 1);
                    sync_colors(&mut self.prefs.colors, t.vfos.len());
                    self.prefs.settings.tuning = t;
                }
                Event::Ended(res) => {
                    if !self.stopping
                        && self.tools.reconnect
                        && matches!(
                            self.prefs.settings.source.kind,
                            Input::Rtl
                                | Input::Native
                                | Input::RtlTcp
                                | Input::Sdrpp
                                | Input::Spyserver
                        )
                        && (res.is_err() || self.samples > 0)
                    {
                        self.tools.failed(self.samples, &self.prefs.settings.source);
                    }
                    self.armed = false;
                    self.primary_pending = false;
                    self.primary_draft = None;
                    self.live_streams.clear();
                    self.stream_status.clear();
                    self.overlays.clear();
                    self.plots.clear();
                    self.buffering.clear();
                    self.return_status.clear();
                    self.monitor_rates.clear();
                    self.refresh = None;
                    self.stream_drafts.clear();
                    self.rsp_model = None;
                    self.scope.snr.clear();
                    self.note = match res {
                        Ok(report) => format!("Stopped · {} samples", report.samples),
                        Err(err) => format!("{err:#}"),
                    };
                    ended = true;
                }
            }
        }
        for frame in s.display.try_iter() {
            let (start, count, delivered, skipped) =
                self.refresh
                    .get_or_insert((std::time::Instant::now(), 0, 0., 0));
            *skipped = frame.skipped_displays;
            *count += 1;
            let elapsed = start.elapsed().as_secs_f32();
            if elapsed >= 1. {
                *delivered = *count as f32 / elapsed;
                *start = std::time::Instant::now();
                *count = 0;
            }
            self.tools
                .monitor
                .update(&frame, self.rate, self.boards.get(&0).map(|d| &d.board));
            self.assistance = frame.assistance;
            self.tones = frame.tones;
            self.tools.call_clock = frame.call_clock;
            self.tools.call_hz = frame.call_hz;
            self.tools.activity = frame.activity;
            self.tools.calls = frame.calls;
            self.tools.channel_hz = frame.channel_hz;
            self.details = frame.details;
            self.levels = frame.levels;
            self.stations = frame.stations;
            self.rds_symbols = frame.rds_symbols;
            self.scan_state = frame.scan_state;
            self.samples = frame.samples;
            self.tools.history(
                &frame.bins,
                frame.samples,
                self.rate,
                self.prefs.replay.seconds,
                self.prefs.settings.tuning.center,
            );
            self.tools.history_hz = frame.history_hz;
            self.tools.history_ms = frame.history_ms;
            self.tools.health = frame.health;
            self.tools.audio_ms = frame.audio_ms;
            self.tools.floor = frame.noise;
            self.tools.field.center = frame.center;
            self.tools.shift = frame.shift;
            self.tools.trigger_file = frame.trigger_file;
            self.tools.capturing = frame.capturing;
            self.scope.push(&frame.bins, &self.prefs);
            self.stream_status = frame.stream_status;
            self.overlays = frame.overlays;
            self.plots = frame.plots;
            self.buffering = frame.buffering;
            self.return_status = frame.return_status;
            self.monitor_rates = frame.monitor_rates;
            self.companion_config.1 = frame.active_returns;
            self.monitors = frame.monitors;
            self.meters = frame.meters;
            self.throughput = frame.throughput;
        }
        if ended {
            self.tools.channel_hz.clear();
            self.tools.trigger_file = None;
            self.tools.shift = (0, false, false);
            self.tools.audio_ms = 0;
            self.tools.capturing = false;
            self.prefs.settings.source.bias_tee = false;
            self.confirm_bias = false;
            self.scanning_range = false;
            self.details.clear();
            self.device_refresh = None;
            self.menu = None;
            self.preparing = false;
            self.rigs = (false, false);
            self.rig_stopped = false;
            self.session = None;
            self.view = None;
            self.stopping = false;
            self.scan = None;
            self.panels.clear();
            self.monitors.clear();
            self.meters.clear();
            self.throughput = 0.;
            self.recording = Paths::default();
        }
        ctx.request_repaint_after(Duration::from_millis(if self.reduced_spectrum {
            80
        } else {
            1000 / self.prefs.settings.fft_fps.max(25) as u64
        }));
    }
    fn recall(&mut self, i: usize) {
        if !self.tools.field.unlocked() {
            return;
        }
        let p = &mut self.prefs;
        let b = &p.library.current().items[i];
        if b.preset.is_some() && self.scan.is_none() && !self.scanning_range {
            if self.session.is_some() {
                self.note = "Stop reception to load decoder settings".into();
                return;
            }
            match b.restore(&mut p.settings, self.active) {
                Ok(rate) => {
                    self.rate = rate;
                    self.note = "Loaded decoder settings".into()
                }
                Err(e) => self.note = e.to_string(),
            }
            return;
        }
        let can = tunable(p.settings.source.kind)
            || p.settings.extra.rig_if != 0
            || self.session.is_none();
        if !tune_bookmark(
            &mut p.settings.tuning,
            self.active,
            b,
            self.rate,
            can,
            p.center_mode,
        ) {
            self.note = b.tune_error();
        }
    }
    fn lockouts(&self) -> Vec<u64> {
        self.prefs
            .lockouts
            .union(&self.temporary)
            .copied()
            .collect()
    }
    fn previous(&mut self) {
        if !self.tools.field.unlocked()
            || self.scanning_range
            || self.scan.is_some()
            || self.tools.watching()
        {
            return;
        }
        if let Some(&hz) = self.last_manual.get(&self.active) {
            let s = &mut self.prefs.settings;
            let can = self.session.is_none() || s.extra.rig_if != 0 || tunable(s.source.kind);
            if !select_frequency(&mut s.tuning, self.active, hz, self.rate, can) {
                self.note = "Previous frequency outside capture".into()
            }
        }
    }
    fn step_bookmark(&mut self, i: usize) {
        let list = &self.prefs.library.current().items;
        let Some(next) = (1..=list.len()).map(|j| (i + j) % list.len()).find(|&j| {
            !self.temporary.contains(&list[j].hz) && !self.prefs.lockouts.contains(&list[j].hz)
        }) else {
            self.scan = None;
            self.note = "All bookmarks excluded".into();
            return;
        };
        self.recall(next);
        self.scan = Some((next, Instant::now() + Duration::from_millis(450)));
    }
    fn scanner(&mut self) {
        if self.hold {
            return;
        }
        if let Some((i, deadline)) = self.scan {
            if self.prefs.library.current().items.is_empty() {
                self.scan = None;
                return;
            }
            if !self.current_sample(self.active) {
                return;
            }
            if self
                .levels
                .get(self.active)
                .is_some_and(|&db| db >= self.prefs.scan_db)
            {
                self.scan = Some((i, Instant::now() + Duration::from_secs(1)));
            } else if Instant::now() > deadline {
                self.step_bookmark(i);
            }
        }
    }
}
impl eframe::App for Radio {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let full = self
            .full_board
            .is_some_and(|id| self.boards.get(&id).is_some_and(|d| d.board.air()))
            && self.session.is_some();
        if full != self.reduced_spectrum {
            self.reduced_spectrum = full;
            self.send(Control::AircraftView(full));
        }
        if self.full_board.is_none()
            && !ctx.wants_keyboard_input()
            && ctx.memory(|m| m.top_modal_layer().is_none())
        {
            if ctx.input(|i| i.key_pressed(egui::Key::End)) && !self.stopping {
                if self.session.is_some() || self.waiting_usb() {
                    self.stop();
                } else {
                    self.start();
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Home)) {
                self.prefs.waterfall = !self.prefs.waterfall;
            }
            if ctx.input(|i| {
                i.key_pressed(egui::Key::F1) || (i.modifiers.shift && i.key_pressed(egui::Key::F10))
            }) {
                self.show_controls = !self.show_controls;
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.show_controls = false;
                self.confirm_bias = false;
                if self.resizing {
                    self.show_controls = true;
                    self.resizing = false;
                }
                self.dragging_panel = None;
            }
        }
        self.poll(ctx);
        if let Some(view) = &mut self.view
            && let Err(error) = view.show(ctx)
        {
            self.view = None;
            self.note = format!(
                "Module view failed ({error}). Check the SDR++ runtime and panel versions, or set SDR_RS_PANEL_MODULE to an empty string."
            );
        }
        let old = self.prefs.settings.tuning.clone();
        let manual = self.scan.is_none() && !self.scanning_range && !self.tools.watching();
        if manual {
            self.hold = false;
            self.weather = false
        }
        if manual
            && self.full_board.is_none()
            && !ctx.wants_keyboard_input()
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && ctx.input(|i| i.key_pressed(egui::Key::Backspace))
        {
            self.previous()
        }
        self.tools_tick(ctx);
        self.orbit_tick();
        self.scanner();
        if let Some(id) = self.full_board {
            if let Some(d) = self.boards.get_mut(&id) {
                let close = egui::CentralPanel::default()
                    .show(ctx, |ui| {
                        d.buffer = (
                            self.samples * 1000 / u64::from(self.rate.max(1)),
                            self.tools.audio_ms,
                        );
                        let close = d.full(
                            ui,
                            std::path::Path::new(&self.prefs.record_dir),
                            &mut self.prefs.places,
                        );
                        if d.view.runways != self.prefs.runways {
                            self.prefs.runways.clone_from(&d.view.runways);
                        }
                        if d.view.watch != self.prefs.watch_ids {
                            self.prefs.watch_ids.clone_from(&d.view.watch);
                        }
                        close
                    })
                    .inner;
                if let Some(stamp) = d.replay.take() {
                    self.send(Control::ReplayReport(stamp));
                }
                if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.full_board = None;
                }
                // The scanner, schedules and orbit tracking still run behind the chart.
                return self.finish_tuning(ctx, old, manual);
            }
            self.full_board = None;
        }
        let screen = ctx.screen_rect();
        let compact =
            screen.width() < 540. || (cfg!(target_os = "android") && screen.width() < 700.);
        let was_center = self.prefs.center_mode;
        egui::TopBottomPanel::top("transport").show(ctx, |ui| {
            self.header(ui, compact);
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            if self.session.is_some() && self.prefs.replay.seconds > 0 {
                self.replay_strip(ui);
            }
            if ctx.screen_rect().height() < 350. {
                ui.horizontal(|ui| {
                    if ui.button("100%").on_hover_text("Reset UI scale").clicked() {
                        self.prefs.scale = 1.;
                        ctx.set_zoom_factor(1.);
                    }
                    ui.label(if self.rig_stopped {
                        "Rig stopped"
                    } else if self.session.is_some() {
                        "Receiving"
                    } else {
                        "Idle"
                    });
                    ui.label(&self.note);
                });
                return;
            }
            ui.horizontal_wrapped(|ui| {
                let live = !self.rig_stopped && self.session.is_some() && self.samples > 0;
                ui.colored_label(
                    if live { ink(ui, MINT) } else { Color32::GRAY },
                    if self.rig_stopped {
                        "Rig stopped"
                    } else if live {
                        "●  LIVE"
                    } else {
                        "○  IDLE"
                    },
                );
                ui.monospace(format!(
                    "{:?}   {:.3} MS/s   {:.1} s",
                    self.prefs.settings.source.kind,
                    self.rate as f32 / 1e6,
                    self.samples as f64 / self.rate.max(1) as f64
                ));
                if !self.prefs.settings.tuning.vfos[self.active].in_capture(self.rate) {
                    ui.colored_label(
                        AMBER,
                        "Channel outside capture. Increase the rate or reduce decimation.",
                    );
                }
                if live && !self.tools.monitor.issue.is_empty() {
                    ui.colored_label(AMBER, self.tools.monitor.issue)
                        .on_hover_text("See Receiver diagnostics under Source");
                }
                if live && let Some(snr) = self.scope.snr.get(self.active) {
                    ui.monospace(format!("Est. SNR {snr:.1} dB"));
                }
                if self.current_sample(self.active)
                    && let Some(Some(station)) = self.stations.get(self.active)
                {
                    ui.colored_label(ink(ui, MINT), format!("RDS  {station}"));
                }
                if let Some(label) = crate::monitor::trigger_label(
                    live,
                    self.tools.shift.2,
                    self.tools.trigger_file.as_deref(),
                ) {
                    ui.colored_label(ink(ui, Color32::LIGHT_RED), label);
                }
                if self.recording != Paths::default() {
                    ui.colored_label(ink(ui, Color32::LIGHT_RED), "● REC");
                }
                if let Some(Some(tone)) = self.tones.get(self.active) {
                    ui.colored_label(ink(ui, MINT), format!("CTCSS {:.1} Hz", *tone as f32 / 10.));
                }
                if self.prefs.settings.source.bias_tee {
                    ui.colored_label(ink(ui, AMBER), "BIAS ON");
                }
                if self.scan.is_some() || self.scanning_range {
                    let text = if self.scanning_range
                        && let Some((hz, state)) = self.scan_state
                    {
                        format!("{state}  {hz} Hz")
                    } else {
                        "Scanning".to_string()
                    };
                    ui.colored_label(ink(ui, AMBER), text);
                }
                if !self.return_status.is_empty() {
                    ui.label(&self.return_status);
                }
                for &id in &self.buffering {
                    let channel = if id == 0 {
                        "I/Q".to_owned()
                    } else {
                        format!("VFO {id} audio")
                    };
                    ui.colored_label(
                        ink(ui, AMBER),
                        format!("Using local {channel} while SDR++ buffers"),
                    );
                }
                if !self.note.is_empty() {
                    ui.colored_label(ink(ui, AMBER), &self.note);
                }
            });
        });
        let mut sidebar_busy = false;
        if self.show_controls && !compact {
            let max = (screen.width() - 250.).max(240.);
            let width = self.prefs.menu_width.clamp(240., max);
            let edge = ctx.available_rect().left() + width;
            let area = ctx.available_rect();
            let radius = if cfg!(target_os = "android") { 12. } else { 5. };
            let (pointer, press, release, down, escape) = ctx.input(|i| {
                (
                    i.pointer.latest_pos(),
                    i.pointer.primary_pressed(),
                    i.pointer.primary_released(),
                    i.pointer.primary_down(),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            let near =
                pointer.is_some_and(|pos| area.contains(pos) && (pos.x - edge).abs() <= radius);
            if press && near {
                self.resizing = true;
            }
            sidebar_busy = self.resizing;
            if near || self.resizing {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if self.resizing {
                if let Some(pos) = pointer {
                    let next = (pos.x - area.left()).clamp(240., max);
                    let x = area.left() + next;
                    ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::new("menu-guide"),
                    ))
                    .vline(x, area.y_range(), egui::Stroke::new(2_f32, MINT));
                    if release && !escape {
                        self.prefs.menu_width = next;
                        self.store();
                    }
                }
                if release || !down || escape {
                    self.resizing = false;
                }
            }
            egui::SidePanel::left("controls")
                .resizable(false)
                .exact_width(width)
                .show(ctx, |ui| {
                    egui::ScrollArea::both().show(ui, |ui| self.controls(ui));
                });
        } else {
            self.resizing = false;
        }
        if !was_center && self.prefs.center_mode {
            let s = &mut self.prefs.settings;
            if self.session.is_none() || s.extra.rig_if != 0 || tunable(s.source.kind) {
                let t = &mut s.tuning;
                let delta = i64::from(t.vfos[self.active].offset);
                if let Some(hz) = t.center.checked_add_signed(delta) {
                    t.center = hz;
                    for v in &mut t.vfos {
                        v.offset = v.offset.saturating_sub(delta as i32);
                    }
                    self.scope.pan = None;
                }
            } else {
                self.prefs.center_mode = false;
                self.note = "This input has a fixed center".into();
            }
        }
        self.prefs.show_menu = self.show_controls;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(ctx.style().visuals.extreme_bg_color))
            .show(ctx, |ui| {
                if compact && self.show_controls {
                    egui::Frame::new()
                        .inner_margin(if ctx.screen_rect().height() < 350. {
                            2
                        } else {
                            10
                        })
                        .fill(ctx.style().visuals.panel_fill)
                        .show(ui, |ui| {
                            egui::ScrollArea::both().show(ui, |ui| self.controls(ui));
                        });
                } else {
                    ui.add_enabled_ui(!sidebar_busy && self.dragging_panel.is_none(), |ui| {
                        self.scope(ui)
                    });
                }
            });
        let drops = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect::<Vec<_>>()
        });
        if !drops.is_empty()
            && drops.iter().all(|f| {
                f.extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            })
        {
            match self.prefs.library.batch(&drops) {
                Ok(msg) => {
                    self.scan = None;
                    self.deleting = false;
                    self.note = msg;
                    self.show_controls = true;
                    self.prefs.open[4] = true;
                    self.layout_epoch = self.layout_epoch.wrapping_add(1);
                }
                Err(e) => self.note = format!("{e:#}"),
            }
        } else if let Some(file) = drops.into_iter().next()
            && self.session.is_none()
            && !self.waiting_usb()
        {
            let src = &mut self.prefs.settings.source;
            src.kind = if file
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("wav"))
            {
                Input::Wav
            } else {
                Input::Raw
            };
            src.address = file.to_string_lossy().into_owned();
            if self.prefs.detect_center
                && let Some(hz) = crate::source::recording_center(&src.address)
            {
                self.prefs.settings.tuning.center = hz;
            }
            self.show_controls = true;
        }
        self.finish_tuning(ctx, old, manual);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.stop();
        self.store();
    }
}
impl Radio {
    fn finish_tuning(&mut self, ctx: &egui::Context, old: crate::engine::Tuning, manual: bool) {
        // Recheck edits to a single channel, including mode and filter drags.
        // A rate change by itself must never change the saved dial.
        let s = &mut self.prefs.settings;
        let t = &mut s.tuning;
        if old.center == t.center && old.vfos.len() == t.vfos.len() {
            let v = &t.vfos[self.active];
            let prev = &old.vfos[self.active];
            if (v.mode, v.bandwidth, v.offset) != (prev.mode, prev.bandwidth, prev.offset)
                && !v.in_capture(self.rate)
            {
                let hz = t.center.saturating_add_signed(v.offset.into());
                if !select_frequency(
                    t,
                    self.active,
                    hz,
                    self.rate,
                    self.session.is_none() || s.extra.rig_if != 0 || tunable(s.source.kind),
                ) {
                    t.vfos[self.active] = prev.clone();
                    self.note = "Channel does not fit in the captured spectrum".into();
                }
            }
        }
        if old.center != self.prefs.settings.tuning.center {
            self.prefs.settings.source.center = self.prefs.settings.tuning.center;
        }
        if old.center != self.prefs.settings.tuning.center
            || old
                .vfos
                .get(self.active)
                .map(|v| (v.mode, v.offset, v.decode_rds))
                != self
                    .prefs
                    .settings
                    .tuning
                    .vfos
                    .get(self.active)
                    .map(|v| (v.mode, v.offset, v.decode_rds))
        {
            self.stations.clear();
            self.scope.snr.clear();
            self.rds_symbols.clear();
            self.details.clear();
        }
        let down = ctx.input(|i| i.pointer.primary_down());
        if manual
            && self.scan.is_none()
            && !self.scanning_range
            && !self.tools.watching()
            && !self.drag_saved
            && old.vfos.len() == self.prefs.settings.tuning.vfos.len()
        {
            let dial = |t: &crate::engine::Tuning| {
                t.center
                    .saturating_add_signed(i64::from(t.vfos[self.active].offset))
            };
            if dial(&old) != dial(&self.prefs.settings.tuning) {
                self.last_manual.insert(self.active, dial(&old));
                self.drag_saved = down;
            }
        }
        if !down {
            self.drag_saved = false
        }
        if old != self.prefs.settings.tuning {
            self.send(Control::Tune(self.prefs.settings.tuning.clone()));
        }
    }
}

#[cfg(test)]
mod recall_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn saved_and_imported_bandwidths_have_the_same_tuning_limits() {
        for mode in Mode::ALL {
            let mut s = Settings::default();
            let max = mode.max_bandwidth();
            let mut b = Bookmark {
                preset: None,
                name: "Station".into(),
                mode,
                bw: max,
                hz: 99_900_000,
            };
            assert!(tune_bookmark(&mut s.tuning, 0, &b, 1_024_000, true, false));
            s.validate().unwrap();
            let before = s.tuning.clone();
            b.bw += 1;
            assert!(!tune_bookmark(&mut s.tuning, 0, &b, 1_024_000, true, false));
            assert_eq!(s.tuning, before);
            assert!(b.tune_error().contains("bandwidth"));
            s.tuning.vfos[0].bandwidth = b.bw;
            s.validate_saved().unwrap();
            assert!(s.validate().is_err());
        }
    }
    #[test]
    fn cw_bookmark_recall_keeps_settings_startable() {
        let mut library = bookmarks::Library::default();
        let value = json!({"bookmarks":{"CW":{"frequency":7030000.0,"bandwidth":50,"mode":5}}});
        library.import(&value, "CW").unwrap();
        let mut s = Settings::default();
        let b = &library.current().items[0];
        assert!(tune_bookmark(&mut s.tuning, 0, b, 1024000, true, false));
        assert_eq!(s.tuning.vfos[0].bandwidth, 50);
        s.validate().unwrap();
        s.tuning.vfos[0].set_mode(Mode::WFM);
        s.validate().unwrap();
        let prev = s.tuning.clone();
        let bad = Bookmark {
            bw: 49,
            ..b.clone()
        };
        assert!(!tune_bookmark(&mut s.tuning, 0, &bad, 1024000, true, false));
        assert_eq!(prev, s.tuning);
    }
    #[test]
    fn favorites_profile_replacement_does_not_create_blank_list() {
        let dir = std::env::temp_dir().join(format!("sdr-rs-fav-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("config.json"),
            r#"{"source":"RTL-SDR","frequency":99900000}"#,
        )
        .unwrap();
        fs::write(dir.join("frequency_manager_config.json"),json!({"selectedList":"Favorites","lists":{"Favorites":{"bookmarks":{"station":{"frequency":99900000,"bandwidth":150000,"mode":1}}}}}).to_string()).unwrap();
        let p = profile::load(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let names: Vec<_> = p
            .library
            .lists
            .iter()
            .map(|l| (l.name.clone(), l.items.len()))
            .collect();
        assert_eq!(names, vec![("Favorites".to_string(), 1)]);
    }
    #[test]
    fn reject_fixed_out_of_band_without_changing_bookmark() {
        let mut library = bookmarks::Library::default();
        library
            .import(
                &json!({"bookmarks":{"X":{"frequency":7030000,"bandwidth":500,"mode":5}}}),
                "stations",
            )
            .unwrap();
        let mut s = Settings::default();
        let prev = s.tuning.clone();
        assert!(!tune_bookmark(
            &mut s.tuning,
            0,
            &library.current().items[0],
            1024000,
            false,
            false
        ));
        assert_eq!(prev, s.tuning);
    }
}

#[test]
fn distinct_themes_and_colors_survive_round_trip() {
    let ctx = egui::Context::default();
    let panels = [0, 2, 1].map(|theme| {
        style(&ctx, theme, &[]);
        let p = Preferences {
            theme,
            colors: (0..12).map(auto_color).collect(),
            full_waterfall_update: false,
            ..Default::default()
        };
        let saved: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(saved.theme, theme);
        assert!(!saved.full_waterfall_update);
        assert_eq!(
            saved
                .colors
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            12
        );
        assert_eq!(ctx.style().visuals.dark_mode, theme != 1);
        ctx.style().visuals.panel_fill
    });
    assert_eq!(panels[0], PANEL);
    assert!(panels[1].g() < panels[0].g() && panels[2].g() > 200);
}

#[cfg(all(test, not(target_os = "android")))]
#[test]
fn idle_rig_can_start_and_keep_the_control_connection() -> anyhow::Result<()> {
    use std::io::{Read, Write};
    let ctx = egui::Context::default();
    let dir = std::env::temp_dir().join(format!("sdr-rs-idle-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let addr = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .to_string();
    let mut p = Preferences::default();
    p.settings.audio = false;
    p.settings.rigctl = addr.clone();
    p.settings.extra.rig_server_manual = true;
    fs::write(dir.join("receiver.json"), serde_json::to_vec(&p)?)?;
    let mut radio = Radio::new(&ctx, dir.clone());
    assert!(radio.session.is_none() && radio.idle_rig.is_none());
    radio.idle_rig = Some((addr.clone(), crate::rig::Rig::bind(&addr)?.unwrap()));
    let mut socket = std::net::TcpStream::connect(addr)?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.write_all(b"\\get_powerstat\n\\start\n")?;
    for _ in 0..100 {
        radio.poll(&ctx);
        if radio.session.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(radio.session.is_some() && radio.idle_rig.is_none());
    socket.write_all(b"\\get_powerstat\n")?;
    let mut result = [0; 11];
    socket.read_exact(&mut result)?;
    assert_eq!(&result, b"0\nRPRT 0\n1\n");
    drop(radio);
    fs::remove_file(dir.join("receiver.json"))?;
    fs::remove_dir(dir)?;
    Ok(())
}

#[cfg(all(test, not(target_os = "android")))]
mod interaction_tests {
    use super::*;
    use eframe::App;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    #[test]
    fn schedule_cancellation_keeps_jobs_but_disarms_start() {
        let mut s = Screen::new("cancel-schedule");
        s.app.prefs.jobs.push(crate::schedule::Job::default());
        s.app.armed = true;
        s.app.stop();
        assert!(!s.app.armed);
        s.app.armed = true;
        s.app.poll(&s.ctx);
        assert!(!s.app.armed);
        let saved: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&s.app.prefs).unwrap()).unwrap();
        assert_eq!(saved.jobs, s.app.prefs.jobs);
    }

    struct Screen {
        app: Radio,
        ctx: egui::Context,
        width: f32,
    }
    impl Screen {
        fn new(id: &str) -> Self {
            let ctx = egui::Context::default();
            let dir = std::env::temp_dir().join(format!("sdr-rs-ui-{}-{id}", std::process::id()));
            // Keep the automatic demo from replacing the test capture rate.
            fs::create_dir_all(&dir).unwrap();
            let mut prefs = Preferences::default();
            prefs.settings.source.kind = Input::Rtl;
            fs::write(
                dir.join("receiver.json"),
                serde_json::to_vec(&prefs).unwrap(),
            )
            .unwrap();
            let mut app = Radio::new(&ctx, dir);
            assert!(app.session.is_none());
            app.prefs.open = [false; 9];
            app.prefs.step = 1000;
            app.prefs.menu_width = 300.;
            app.prefs.settings.audio = false;
            app.prefs.settings.source.kind = Input::Rtl;
            app.prefs.settings.tuning.center = 99_900_000;
            app.prefs.settings.tuning.vfos = vec![Vfo {
                mode: Mode::WFM,
                bandwidth: 150000,
                offset: 0,
                ..Default::default()
            }];
            app.prefs.settings.source.rate = 1_000_000;
            app.rate = 1_000_000;
            let mut screen = Self {
                app,
                ctx,
                width: 1240.,
            };
            screen.frame(vec![]);
            screen.frame(vec![]);
            screen
        }
        fn frame(&mut self, events: Vec<Event>) -> u64 {
            let mut frame = eframe::Frame::_new_kittest();
            let _ = self.ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 780.))),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| self.app.update(ctx, &mut frame),
            );
            let t = &self.app.prefs.settings.tuning;
            t.center.saturating_add_signed(i64::from(t.vfos[0].offset))
        }
        fn drag(&mut self, x: f32, end: f32) -> u64 {
            let a = pos2(x, 235.);
            let b = pos2(end, 235.);
            let button = |pos, pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(a)]);
            self.frame(vec![button(a, true)]);
            let dial = self.frame(vec![Event::PointerMoved(b)]);
            for _ in 0..12 {
                assert_eq!(self.frame(vec![]), dial, "held at {end}");
            }
            assert_eq!(self.frame(vec![button(b, false)]), dial);
            dial
        }
    }
    #[test]
    fn draggable_plugin_marker_captures_the_plot_without_bookmarks() {
        let mut s = Screen::new("marker");
        let mut marker = crate::plugins::Marker::default();
        marker.movable = true;
        s.app.overlays.push(marker);
        let before = s.app.prefs.settings.tuning.clone();
        assert_eq!(s.drag(770., 880.), 99_900_000);
        assert_eq!(s.app.prefs.settings.tuning, before);
        s.app.overlays[0].movable = false;
        assert_ne!(s.drag(770., 880.), 99_900_000);
    }
    #[test]
    fn sidebar_never_tunes() {
        let mut s = Screen::new("border");
        let before = s.app.prefs.settings.tuning.clone();
        assert_eq!(s.drag(300., 450.), 99_900_000);
        assert_eq!(s.app.prefs.settings.tuning, before);
        assert!((s.app.prefs.menu_width - 450.).abs() < 2.);
    }
    #[test]
    fn panel_drags_respect_lock_and_700_point_layout() {
        let mut s = Screen::new("panel-drag");
        s.width = 700.;
        s.app.prefs.open.fill(false);
        s.app.layout_epoch += 1;
        s.frame(vec![]);
        s.frame(vec![]);
        let order = s.app.prefs.order.clone();
        for locked in [true, false] {
            s.app.prefs.lock_menu = locked;
            let from = s.app.headings[&order[0]].center();
            let to = s.app.headings[&order[2]].center() + vec2(0., 3.);
            let button = |pos, pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            s.frame(vec![Event::PointerMoved(from)]);
            s.frame(vec![button(from, true)]);
            s.frame(vec![Event::PointerMoved(to)]);
            s.frame(vec![button(to, false)]);
            assert_eq!(s.app.prefs.order == order, locked);
            assert_eq!(s.app.prefs.settings.tuning.center, 99900000);
        }
        assert_eq!(s.app.prefs.order[2], order[0]);
    }
    #[test]
    fn separate_channel_settings_follow_their_own_monitor() {
        let mut s = Screen::new("own-monitor");
        s.app.prefs.separate_panels = true;
        s.app.prefs.settings.tuning.vfos.push(Vfo {
            mode: Mode::RAW,
            raw_rate_lock: true,
            ..Default::default()
        });
        s.app.monitor_rates = vec![Some(48000), Some(96000)];
        let _ = s.ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| s.app.channel_controls(ui, 1));
        });
        let radios = &s.app.prefs.settings.tuning.vfos;
        assert_eq!(s.app.active, 0);
        assert_eq!(radios[0].bandwidth, 150000);
        assert_eq!(radios[1].bandwidth, 96000);
    }
    #[test]
    fn narrow_transport_keeps_start_mute_and_frequency_visible() {
        let mut s = Screen::new("narrow");
        for (width, large) in [(320., false), (360., false), (412., false), (320., true)] {
            s.width = width;
            if large {
                s.ctx.style_mut(|style| {
                    style
                        .text_styles
                        .get_mut(&egui::TextStyle::Button)
                        .unwrap()
                        .size = 20.;
                    style
                        .text_styles
                        .get_mut(&egui::TextStyle::Heading)
                        .unwrap()
                        .size = 28.;
                });
            }
            s.frame(vec![]);
            s.frame(vec![]);
            let rects = &s.app.transport_test;
            assert_eq!(rects.len(), 3);
            for r in rects {
                assert!(
                    r.left() >= 0. && r.right() <= width && r.bottom() < 175.,
                    "{width} {r:?}"
                );
            }
            let pos = rects[1].center();
            s.frame(vec![Event::PointerMoved(pos)]);
            let old = s.app.prefs.settings.tuning.vfos[0].muted;
            for pressed in [true, false] {
                s.frame(vec![Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }]);
            }
            assert_ne!(s.app.prefs.settings.tuning.vfos[0].muted, old);
        }
    }
    #[test]
    fn drag_a_recorder_between_main_sections_and_restore() {
        let mut s = Screen::new("mixed-drag");
        s.app.prefs.separate_panels = true;
        s.app.prefs.lock_menu = false;
        s.app.prefs.open.fill(false);
        s.app.layout_epoch += 1;
        s.frame(vec![]);
        s.frame(vec![]);
        let from = s.app.headings[&10].center();
        let to = s.app.headings[&3].center() + vec2(0., 3.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for event in [
            Event::PointerMoved(from),
            button(from, true),
            Event::PointerMoved(to),
            button(to, false),
        ] {
            s.frame(vec![event]);
        }
        let order = s.app.prefs.instance_order.clone();
        assert!(
            order.windows(2).any(|w| w == ["panel3", "recorder0"]),
            "{order:?}"
        );
        s.app.prefs = serde_json::from_slice(&serde_json::to_vec(&s.app.prefs).unwrap()).unwrap();
        s.frame(vec![]);
        assert_eq!(s.app.prefs.instance_order, order);
        assert_eq!(s.app.prefs.settings.tuning.center, 99900000);
    }
    #[test]
    fn full_screen_reports_do_not_swallow_scan_retunes() {
        let mut s = Screen::new("reports-scan");
        s.app.prefs.library.current_mut().items = vec![Bookmark {
            name: "Distant station".into(),
            hz: 109_000_000,
            mode: Mode::AM,
            bw: 10000,
            preset: None,
        }];
        s.app.tools.channel_hz = vec![Some(99_900_000)];
        s.app.levels = vec![-130.];
        s.app.scan = Some((0, Instant::now() - Duration::from_secs(1)));
        s.app.boards.insert(0, Default::default());
        s.app.full_board = Some(0);
        assert_eq!(s.frame(vec![]), 109_000_000);
        assert_eq!(
            s.app.prefs.settings.source.center,
            s.app.prefs.settings.tuning.center
        );
        assert_ne!(s.app.prefs.settings.source.center, 99_900_000);
    }

    #[test]
    fn locked_bookmarks_cannot_change_dial_or_mode() {
        let mut s = Screen::new("locked_bookmark");
        s.app.prefs.library.current_mut().items.insert(
            0,
            Bookmark {
                preset: None,
                name: "test".into(),
                hz: 100_100_000,
                mode: Mode::AM,
                bw: 10000,
            },
        );
        let before = s.app.prefs.settings.tuning.clone();
        s.app.tools.field.locked = true;
        s.app.recall(0);
        assert_eq!(s.frame(vec![]), 99_900_000);
        assert_eq!(s.app.prefs.settings.tuning, before);
        s.app.tools.field.locked = false;
        s.app.recall(0);
        assert_eq!(s.frame(vec![]), 100_100_000);
        assert_eq!(s.app.prefs.settings.tuning.vfos[0].mode, Mode::AM);
    }

    #[test]
    fn lock_prevents_plot_drag_and_keyboard_retune() {
        let mut s = Screen::new("dial_lock");
        s.app.tools.field.locked = true;
        assert_eq!(s.drag(770., 1224.), 99_900_000);
        s.frame(vec![Event::PointerMoved(pos2(840., 235.))]);
        assert_eq!(
            s.frame(vec![Event::Key {
                key: Key::ArrowRight,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE
            }]),
            99_900_000
        );
        s.app.tools.field.locked = false;
        assert_ne!(s.drag(770., 1224.), 99_900_000);
    }
    #[test]
    fn previous_swaps_full_gestures_and_honors_lock() {
        let mut s = Screen::new("previous");
        let new = s.drag(770., 1150.);
        assert_ne!(new, 99900000);
        assert_eq!(s.app.last_manual.get(&0), Some(&99900000));
        let key = |pressed| Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(s.frame(vec![key(true)]), 99900000);
        s.frame(vec![key(false)]);
        assert_eq!(s.frame(vec![key(true)]), new);
        s.app.tools.field.locked = true;
        s.app.previous();
        assert_eq!(s.frame(vec![]), new);
    }
    #[test]
    fn saved_exclusions_survive_preference_reload() {
        let mut s = Screen::new("exclusions");
        s.app.prefs.lockouts.insert(99900000);
        s.app.temporary.insert(100100000);
        assert_eq!(s.app.lockouts(), vec![99900000, 100100000]);
        let p: Preferences =
            serde_json::from_str(&serde_json::to_string(&s.app.prefs).unwrap()).unwrap();
        assert!(p.lockouts.contains(&99900000));
        assert!(!p.lockouts.contains(&100100000));
    }
    #[test]
    fn drag_has_a_fixed_origin_and_absolute_grid() {
        for (i, end) in [315., 1224., 1410., 848.].into_iter().enumerate() {
            let mut s = Screen::new(&format!("hold{i}"));
            s.app.prefs.settings.tuning.center += 220;
            let hz = s.drag(770., end);
            assert_eq!(hz % 1000, 0);
            assert!(hz.abs_diff(99_900_000) <= 500_000, "dial {hz} at {end}");
            if end > 770. {
                assert!(hz > 99_900_000)
            } else {
                assert!(hz < 99_900_000)
            }
        }
    }
    #[test]
    fn arrows_only_tune_over_plot() {
        for (x, expected) in [(80., 99_900_000), (840., 99_901_000)] {
            let mut s = Screen::new("arrows");
            s.frame(vec![Event::PointerMoved(pos2(x, 235.))]);
            assert_eq!(
                s.frame(vec![Event::Key {
                    key: Key::ArrowRight,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE
                }]),
                expected
            );
        }
    }
    #[test]
    fn opening_panels_preserves_receiver_values() {
        for (mode, width) in [(Mode::WFM, 250000), (Mode::NFM, 50000), (Mode::RAW, 96000)] {
            let mut s = Screen::new("settings");
            let v = &mut s.app.prefs.settings.tuning.vfos[0];
            v.mode = mode;
            v.bandwidth = width;
            v.raw_rate_lock = false;
            for level in [-150., -130., -110., 0.] {
                s.app.prefs.scan_range.threshold = level;
                for panel in [1, 3] {
                    s.app.prefs.open = [false; 9];
                    s.app.prefs.open[panel] = true;
                    for _ in 0..6 {
                        s.frame(vec![]);
                    }
                    assert_eq!(s.app.prefs.settings.tuning.vfos[0].bandwidth, width);
                    assert_eq!(s.app.prefs.scan_range.threshold, level);
                }
            }
        }
    }
}
