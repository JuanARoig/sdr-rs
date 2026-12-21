//! Read a bounded set of SDR++ settings. Do not follow paths inside the files.
use super::*;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{io::Read, path::Path};
const LIMIT: u64 = 8 * 1024 * 1024;
fn read(path: &Path) -> Result<Value> {
    let mut bytes = vec![];
    let f = fs::File::open(path).with_context(|| path.display().to_string())?;
    ensure!(f.metadata()?.is_file(), "Expected a settings file");
    f.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Profile exceeds 8 MiB per file"
    );
    let v: Value = serde_json::from_slice(&bytes)?;
    ensure!(v.is_object(), "Expected a JSON object");
    Ok(v)
}
fn num(v: &Value, d: f64) -> f64 {
    v.as_f64().unwrap_or(d)
}
fn flag(v: &Value, d: bool) -> bool {
    v.as_bool().unwrap_or(d)
}
pub fn import_profile(path: &Path) -> Result<Settings> {
    Ok(load(path)?.settings)
}
pub(super) fn load(path: &Path) -> Result<Preferences> {
    let file = if path.is_dir() {
        path.join("config.json")
    } else {
        path.to_path_buf()
    };
    let dir = file.parent().context("No profile folder")?;
    let config = read(&file)?;
    let sibling = |name: &str| -> Result<Value> {
        let p = dir.join(name);
        if !p.try_exists()? {
            return Ok(Value::Null);
        }
        ensure!(
            fs::symlink_metadata(&p)?.is_file(),
            "Expected regular file {name}"
        );
        read(&p)
    };
    let mut p = convert(
        &config,
        &sibling("radio_config.json")?,
        &sibling("rtl_sdr_config.json")?,
        &sibling("recorder_config.json")?,
    )?;
    let lists = sibling("frequency_manager.json")?;
    if lists["lists"].as_object().is_some_and(|v| !v.is_empty()) || lists["bookmarks"].is_object() {
        p.library.import(&lists, "SDR++")?;
    }
    import_source(&config, &mut p.settings, sibling)?;
    if p.settings.extra.decoder == crate::decoder::Kind::Meteor {
        let meteor = sibling("meteor_demodulator_config.json")?;
        let name = instance(&config, "meteor_demodulator", "Meteor Demodulator");
        p.settings.extra.oqpsk = flag(&meteor[name]["oqpsk"], false);
    }
    p.settings.validate()?;
    Ok(p)
}
fn instance<'a>(c: &'a Value, id: &str, default: &'a str) -> &'a str {
    c["moduleInstances"]
        .as_object()
        .and_then(|v| {
            v.iter()
                .find(|(_, m)| m["module"] == id && flag(&m["enabled"], true))
        })
        .map(|(name, _)| name.as_str())
        .unwrap_or(default)
}
fn import_source(
    c: &Value,
    s: &mut Settings,
    sibling: impl Fn(&str) -> Result<Value>,
) -> Result<()> {
    // Copy transport and sample details only. Addresses require explicit user entry.
    let src = &mut s.source;
    match c["source"].as_str().unwrap_or("") {
        "Network" => {
            let value = sibling("network_source_config.json")?;
            let v = &value[instance(c, "network_source", "Network Source")];
            src.kind = if v["protocol"] == "UDP" {
                Input::Udp
            } else {
                Input::Tcp
            };
            src.rate = num(&v["samplerate"], 1024000.) as u32;
            src.format = match v["sampleType"].as_str() {
                Some("Float32") => Format::Cf32,
                Some("Int8") => Format::Cs8,
                Some("Int32") => Format::Cs32,
                _ => Format::Cs16,
            };
        }
        "SpyServer" => src.kind = Input::Spyserver,
        "SDR++ Server" => {
            let v = sibling("sdrpp_server_source_config.json")?;
            src.kind = Input::Sdrpp;
            let key = format!("{}:{}", v["hostname"].as_str().unwrap_or(""), v["port"]);
            let opts = &v["servers"][key];
            src.compression = flag(&opts["compression"], false);
            use crate::protocol::Pcm;
            src.remote_format = match opts["sampleType"].as_str() {
                Some("Int8") => Pcm::I8,
                Some("Float32") => Pcm::F32,
                _ => Pcm::I16,
            };
        }
        "RTL-TCP" => {
            let v = sibling("rtl_tcp_config.json")?;
            src.kind = Input::RtlTcp;
            src.rate = num(&v["sampleRate"], 1024000.) as u32;
            src.ppm = num(&v["ppm"], 0.) as i32;
            src.digital_agc = flag(&v["rtlAgc"], false);
            src.direct = match v["directSamplingMode"].as_u64() {
                Some(1) => crate::source::Direct::I,
                Some(2) => crate::source::Direct::Q,
                _ => Default::default(),
            };
        }
        _ => {}
    }
    Ok(())
}
fn convert(c: &Value, radios: &Value, rtl: &Value, rec: &Value) -> Result<Preferences> {
    ensure!(
        c["frequency"].is_number() || c["moduleInstances"].is_object(),
        "Missing SDR++ profile keys"
    );
    let mut p = Preferences::default();
    let s = &mut p.settings;
    s.audio = false;
    s.tuning.center = num(&c["frequency"], 100e6).round() as u64;
    s.source.center = s.tuning.center;
    s.tuning.swap = flag(&c["invertIQ"], false);
    s.tuning.dc_block = flag(&c["iqCorrection"], false);
    s.extra.decimate = num(&c["decimation"], 1.) as u32;
    if let Some(map) = c["offsets"].as_object() {
        for (key, v) in map.iter().take(256) {
            p.converters.insert(key.clone(), num(v, 0.) as i64);
        }
    }
    let key = c["selectedOffset"].as_str().unwrap_or("None");
    s.extra.converter = match key {
        "Manual" => num(&c["manualOffset"], 0.) as i64,
        "None" => 0,
        _ => *p.converters.get(key).unwrap_or(&0),
    };
    let src = c["source"].as_str().unwrap_or("");
    if src == "RTL-SDR" {
        s.source.kind = Input::Rtl;
        if let Some(devices) = rtl["devices"].as_object() {
            let dev = rtl["device"]
                .as_str()
                .and_then(|k| devices.get(k))
                .or_else(|| devices.values().next())
                .unwrap_or(&Value::Null);
            s.source.rate = num(&dev["sampleRate"], 1024000.) as u32;
            s.source.digital_agc = flag(&dev["rtlAgc"], false);
            s.source.offset_tuning = flag(&dev["offsetTuning"], false);
            s.source.ppm = num(&dev["ppm"], 0.) as i32;
            s.source.direct = match dev["directSampling"].as_u64() {
                Some(1) => crate::source::Direct::I,
                Some(2) => crate::source::Direct::Q,
                _ => Default::default(),
            };
            if !flag(&dev["tunerAgc"], true) {
                s.source.gain = dev["gain"]
                    .as_u64()
                    .and_then(|n| crate::source::GAIN_STEPS.get(n as usize))
                    .map(|g| *g as f32 / 10.);
            }
        }
    } else if let Some(&(name, _, rate)) = crate::native::DRIVERS
        .iter()
        .find(|(_, label, _)| label.eq_ignore_ascii_case(src))
    {
        s.source.kind = Input::Native;
        s.source.address = name.into();
        s.source.rate = rate;
    }
    s.fft = num(&c["fftSize"], 4096.) as usize;
    s.fft_fps = num(&c["fftRate"], 33.).clamp(1., 60.) as u32;
    use crate::dsp::Window;
    s.window = match c["fftWindow"].as_u64() {
        Some(0) => Window::Rectangular,
        Some(1) => Window::Blackman,
        Some(2) => Window::Nuttall,
        _ => Window::Hann,
    };
    p.center_mode = flag(&c["centerTuning"], false);
    p.theme = match c["theme"].as_str() {
        Some("Dark") => 2,
        Some("Light") => 1,
        _ => 0,
    };
    p.hold = flag(&c["fftHold"], false);
    p.decay = (num(&c["fftHoldSpeed"], 80.) / 10.).clamp(0., 100.) as f32;
    let response = |k: &str| {
        if flag(&c[k], false) {
            (num(&c[format!("{k}Speed")], 100.) / (s.fft_fps * 10) as f64).clamp(0.01, 1.) as f32
        } else {
            1.
        }
    };
    p.smoothing = response("fftSmoothing");
    p.snr_response = response("snrSmoothing");
    p.waterfall = flag(&c["showWaterfall"], true);
    p.scale = num(&c["uiScale"], 1.).clamp(0.75, 2.) as f32;
    p.menu_width = num(&c["menuWidth"], 294.).clamp(240., 440.) as f32;
    p.split = (num(&c["fftHeight"], 300.) / num(&c["windowSize"]["h"], 720.).max(1.))
        .clamp(0.2, 0.8) as f32;
    p.floor = num(&c["min"], -100.).clamp(-150., -20.) as f32;
    p.range = (num(&c["max"], 0.) as f32 - p.floor).clamp(20., 150.);
    let (plans, palettes) = assets::load();
    p.plan = plans
        .iter()
        .position(|b| c["bandPlan"] == b.name)
        .unwrap_or(p.plan);
    p.palette = palettes
        .iter()
        .position(|b| c["colorMap"] == b.name)
        .unwrap_or(p.palette);
    p.band_pos = if flag(&c["bandPlanEnabled"], true) {
        num(&c["bandPlanPos"], 0.).clamp(0., 1.) as u8
    } else {
        2
    };
    p.order.clear();
    let mut names = vec![];
    let mut recorders = Vec::new();
    let mut decoders = Vec::new();
    if let Some(modules) = c["moduleInstances"].as_object() {
        for (name, m) in modules {
            if !flag(&m["enabled"], true) {
                continue;
            }
            let id = m["module"].as_str().or(m.as_str()).unwrap_or("");
            match id {
                "radio" => names.push(name.as_str()),
                "recorder" => recorders.push(name.as_str()),
                "meteor_demodulator" => decoders.push(crate::decoder::Kind::Meteor),
                "atv_decoder" => decoders.push(crate::decoder::Kind::Atv),
                "pocsag_decoder" => decoders.push(crate::decoder::Kind::Pocsag),
                "m17_decoder" => decoders.push(crate::decoder::Kind::M17),
                _ => {}
            }
        }
    }
    ensure!(
        decoders.len() <= 17 && recorders.len() <= 17,
        "Too many modules"
    );
    if let Some((first, rest)) = decoders.split_first() {
        s.extra.decoder = *first;
        for kind in rest {
            let mut p = crate::options::DecoderProfile::capture(&s.extra);
            p.decoder = *kind;
            s.extra.decoders.push(p);
        }
    }
    let recorder = recorders.first().copied().unwrap_or("Recorder");
    if names.is_empty() {
        names.push("Radio");
    }
    ensure!(
        names.len() <= MAX_VFOS,
        "Profile exceeds eight enabled radios"
    );
    if let Some(menu) = c["menuElements"].as_array() {
        for entry in menu {
            let name = entry["name"].as_str().unwrap_or("");
            let id = match name {
                "Source" => 0,
                "Recorder" => 2,
                "Scanner" => 3,
                "Frequency Manager" => 4,
                "Display" | "Band Plan" => 5,
                "Sinks" | "Rigctl Server" => 6,
                "Radio" => 1,
                _ if names.contains(&name) => 1,
                _ => continue,
            };
            if !p.order.contains(&id) {
                p.order.push(id);
                p.open[id] = flag(&entry["open"], true);
            }
        }
    }
    normalize(&mut p.order);
    s.tuning.vfos.clear();
    for (i, &name) in names.iter().enumerate() {
        if let Some(hex) = c["vfoColors"][name]
            .as_str()
            .and_then(|c| c.strip_prefix('#'))
            && hex.len() == 6
            && let Ok(rgb) = u32::from_str_radix(hex, 16)
        {
            let [_, r, g, b] = rgb.to_be_bytes();
            p.colors[i] = [r, g, b];
        }
        let r = &radios[name];
        let stream = &c["streams"][name];
        let mode = *bookmarks::MODES
            .get(r["selectedDemodId"].as_u64().unwrap_or(1) as usize)
            .context("Unsupported SDR++ mode")?;
        let parse_mode = |mode: Mode| {
            let m = &r[format!("{mode:?}")];
            let mut v = Vfo {
                mode,
                ..Default::default()
            };
            v.offset = num(&c["vfoOffsets"][name], 0.).round() as i32;
            v.volume = num(&stream["volume"], 0.45).clamp(0., 1.) as f32;
            v.muted = flag(&stream["muted"], false);
            v.bandwidth = num(&m["bandwidth"], mode.bandwidth() as f64).clamp(100., 350000.) as u32;
            v.snap_hz = num(&m["snapInterval"], 0.).clamp(0., 1e6) as u32;
            if flag(&m["squelchEnabled"], false) || m["squelchMode"] == "level" {
                v.squelch = num(&m["squelchLevel"], -120.).clamp(-120., 0.) as f32;
            }
            v.stereo = flag(&m["stereo"], true);
            v.high_pass = if flag(&m["highPass"], false) { 300 } else { 0 };
            v.low_pass = if flag(&m["lowPass"], false) { 15000 } else { 0 };
            v.decode_rds = flag(&m["rds"], true);
            v.incremental_rds = flag(&m["rdsIncremental"], true);
            if m["rdsRegion"] == "eu" {
                v.rds_region = crate::rds::Region::Europe;
            }
            v.deemphasis = match m["deempMode"].as_str() {
                Some("None") => 0,
                Some("22us") => 22,
                Some("50us") => 50,
                _ => 75,
            };
            if flag(&m["noiseBlankerEnabled"], false) {
                v.blanker_db = num(&m["noiseBlankerLevel"], 15.).abs().clamp(1., 60.) as u8;
            }
            if flag(&m["FMIFNREnabled"], false) {
                v.fm_nr = 100;
            }
            v
        };
        let mut v = parse_mode(mode);
        for other in Mode::ALL {
            if other != mode && r[format!("{other:?}")].is_object() {
                v.modes.insert(
                    format!("{other:?}"),
                    crate::dsp::ModeSettings::capture(&parse_mode(other)),
                );
            }
        }
        s.tuning.vfos.push(v);
    }
    let r = &rec[recorder];
    p.record_utc = r["timezone"] == "utc";
    if let Some(vol) = r["audioVolume"].as_f64().filter(|v| *v > 0.) {
        s.recording.gain_db = (20. * vol.log10()).clamp(-20., 20.) as f32;
    }
    s.recording.mono = !flag(&r["stereo"], true);
    s.recording.skip_silence = flag(&r["ignoreSilence"], false);
    s.recording.vfo = names.iter().position(|name| r["audioStream"] == **name);
    for name in recorders.into_iter().skip(1) {
        let r = &rec[name];
        let options = crate::sink::RecordOptions {
            vfo: names.iter().position(|n| r["audioStream"] == **n),
            mono: !flag(&r["stereo"], true),
            skip_silence: flag(&r["ignoreSilence"], false),
            ..Default::default()
        };
        s.extra.recorders.push(crate::options::RecorderProfile {
            options,
            ..Default::default()
        });
    }
    Ok(p)
}
pub(super) fn normalize(order: &mut Vec<usize>) {
    let mut seen = [false; 9];
    order.retain(|&i| i < 9 && !std::mem::replace(&mut seen[i], true));
    order.extend((0..9).filter(|&i| !seen[i]));
}
#[test]
fn network_profile_does_not_connect() {
    use serde_json::json;
    let mut settings = Settings::default();
    import_source(&json!({"source":"Network"}),&mut settings,|_|Ok(json!({"Network Source":{"protocol":"UDP","host":"127.0.0.1","port":12345,"sampleType":"Int32","samplerate":2048000}}))).unwrap();
    assert_eq!(settings.source.kind, Input::Udp);
    assert!(settings.source.address.is_empty());
    assert_eq!(settings.source.format, Format::Cs32);
    assert_eq!(settings.source.rate, 2048000);
}
#[test]
fn profile_converts_but_does_not_grant_permissions() {
    use serde_json::json;
    let c = json!({"frequency":99655000.0,"source":"RTL-SDR","moduleInstances":{"FM":{"module":"radio"},"Data":{"module":"radio"},"Other":{"module":"unknown"}},"vfoOffsets":{"FM":245000},"menuElements":[{"name":"Display","open":false}],"selectedOffset":"LNB","offsets":{"LNB":-9750000000i64},"uiScale":1.25,"modules":["bad.dylib"]});
    let p = convert(
        &c,
        &json!({"FM":{"selectedDemodId":1,"WFM":{"snapInterval":100000,"rdsIncremental":false}}}),
        &json!({"devices":{"RTL":{"biasT":true,"sampleRate":2048000}}}),
        &Value::Null,
    )
    .unwrap();
    p.settings.validate().unwrap();
    assert_eq!(p.settings.tuning.vfos.len(), 2);
    assert_eq!(p.order[0], 5);
    assert!(!p.open[5]);
    assert_eq!(p.settings.extra.converter, -9750000000);
    assert!(
        p.settings.extra.plugins.is_empty()
            && !p.settings.source.bias_tee
            && p.settings.rigctl.is_empty()
    );
    assert_eq!(p.settings.source.rate, 2048000);
    assert_eq!(p.settings.tuning.vfos[1].snap_hz, 100000);
    assert!(!p.settings.tuning.vfos[1].incremental_rds);
}
#[test]
fn import_modes_modules_and_colors() {
    use serde_json::json;
    let mut p=convert(&json!({"centerTuning":true,"vfoColors":{"Radio":"#1080ff"},"moduleInstances":{"Radio":{"module":"radio"},"D1":{"module":"meteor_demodulator"},"D2":{"module":"pocsag_decoder"},"R1":{"module":"recorder"},"R2":{"module":"recorder"}}}),
 &json!({"Radio":{"selectedDemodId":1,"WFM":{"snapInterval":100000},"AM":{"snapInterval":9000,"bandwidth":8000,"squelchEnabled":true,"squelchLevel":-65}}}),&Value::Null,&Value::Null).unwrap();
    assert!(p.center_mode);
    assert_eq!(p.colors[0], [16, 128, 255]);
    assert_eq!(p.settings.extra.decoders.len(), 1);
    assert_eq!(p.settings.extra.recorders.len(), 1);
    assert!(!p.settings.extra.recorders[0].enabled);
    let v = &mut p.settings.tuning.vfos[0];
    v.set_mode(Mode::AM);
    assert_eq!((v.snap_hz, v.bandwidth, v.squelch), (9000, 8000, -65.));
    v.set_mode(Mode::WFM);
    assert_eq!(v.snap_hz, 100000);
}
