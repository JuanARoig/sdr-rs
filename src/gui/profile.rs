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
fn decoder_kind(id: &str) -> Option<crate::decoder::Kind> {
    match id {
        "meteor_demodulator" => Some(crate::decoder::Kind::Meteor),
        "atv_decoder" => Some(crate::decoder::Kind::Atv),
        "pager_decoder" | "pocsag_decoder" => Some(crate::decoder::Kind::Pocsag),
        "vor_receiver" => Some(crate::decoder::Kind::Vor),
        "dab_decoder" => Some(crate::decoder::Kind::Dab),
        "weather_sat_decoder" => Some(crate::decoder::Kind::Hrpt),
        "falcon9_decoder" => Some(crate::decoder::Kind::Falcon9),
        "kg_sstv_decoder" => Some(crate::decoder::Kind::KgStv),
        "ryfi_decoder" => Some(crate::decoder::Kind::Ryfi),
        "m17_decoder" => Some(crate::decoder::Kind::M17),
        _ => None,
    }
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
    let lists = if dir.join("frequency_manager_config.json").try_exists()? {
        sibling("frequency_manager_config.json")?
    } else {
        sibling("frequency_manager.json")?
    };
    if lists["lists"].as_object().is_some_and(|v| !v.is_empty()) || lists["bookmarks"].is_object() {
        // Profile load replaces the library. Explicit list imports still merge.
        p.library.lists.clear();
        p.library.import(&lists, "SDR++")?;
    }
    import_source(&config, &mut p.settings, sibling)?;
    crate::source::validate_rate(p.settings.source.rate).context("Invalid imported sample rate")?;
    let meteor = sibling("meteor_demodulator_config.json")?;
    let speakers = sibling("audio_sink_config.json")?;
    let new_speakers = sibling("new_audio_sink_config.json")?;
    let net = sibling("network_sink_config.json")?;
    let iq = sibling("iq_exporter_config.json")?;
    let scanner = sibling("scanner_config.json")?;
    let client = sibling("rigctl_client_config.json")?;
    let server = sibling("rigctl_server_config.json")?;
    let mut channel = 0;
    let mut decoder = 0;
    if let Some(modules) = config["moduleInstances"].as_object() {
        for (name, m) in modules {
            let id = m["module"].as_str().or(m.as_str()).unwrap_or("");
            // Keep radio indexing identical in both passes, including disabled entries.
            if id != "radio" && decoder_kind(id).is_none() && !flag(&m["enabled"], true) {
                continue;
            }
            let offset = num(&config["vfoOffsets"][name], 0.).round() as i32;
            let x = &mut p.settings.extra;
            match id {
                "scanner" => {
                    // Upstream stores no scanner file in some versions.
                    let raw = if scanner[name].is_object() {
                        &scanner[name]
                    } else if scanner.is_object() {
                        &scanner
                    } else {
                        &config["scanner"]
                    };
                    if raw.is_object() {
                        let r = &mut p.scan_range;
                        let hz = |key: &str, d: u64| num(&raw[key], d as f64).round() as u64;
                        r.start = hz("startFreq", r.start);
                        r.stop = hz("stopFreq", r.stop);
                        r.step = hz("interval", r.step);
                        r.passband_pct =
                            hz("passbandRatio", r.passband_pct.into()).clamp(1, 100) as u8;
                        r.dwell_ms = hz("tuningTime", r.dwell_ms.into()).clamp(100, 60000) as u32;
                        r.linger_ms = hz("lingerTime", r.linger_ms.into()).min(60000) as u32;
                        r.threshold =
                            num(&raw["level"], r.threshold.into()).clamp(-150., 0.) as f32;
                        r.reverse = flag(&raw["reverse"], false);
                        ensure!(
                            r.start <= r.stop && r.step > 0,
                            "Invalid scanner range in {name}"
                        );
                        p.import_notes.push(format!(
                            "{name} scan range imported. Start scanning manually."
                        ));
                    } else {
                        p.import_notes
                            .push(format!("{name} has no saved scan range."));
                    }
                }
                "rigctl_server" | "rigctl_client" => {
                    let listener = id == "rigctl_server";
                    let r = if listener {
                        &server[name]
                    } else {
                        &client[name]
                    };
                    if !r.is_object() {
                        p.import_notes
                            .push(format!("{name} has no saved rig settings."));
                        continue;
                    }
                    let host = r["host"].as_str().unwrap_or("localhost");
                    let port = r["port"].as_u64().unwrap_or(4532);
                    ensure!(
                        (1..=65535).contains(&port)
                            && !host.is_empty()
                            && host.len() <= 255
                            && host
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b)),
                        "Invalid rig address in {name}"
                    );
                    let addr = if host.contains(':') {
                        format!("[{host}]:{port}")
                    } else {
                        format!("{host}:{port}")
                    };
                    if listener {
                        if !p.settings.rigctl.is_empty() {
                            p.import_notes
                                .push(format!("Skipped additional rig server {name}."));
                            continue;
                        }
                        x.rig_server_manual = true;
                        p.settings.rigctl = addr.clone();
                        x.rig_lock_frequency = !flag(&r["tuning"], true);
                        x.rig_lock_center = x.rig_lock_frequency;
                        x.rig_lock_power = true;
                        x.rig_vfo = p
                            .settings
                            .tuning
                            .vfos
                            .iter()
                            .position(|v| r["vfo"] == v.name)
                            .map_or(0, |i| i + 1);
                        x.rig_recorder = x
                            .recorders
                            .iter()
                            .position(|v| r["recorder"] == v.name)
                            .map_or(0, |i| i + 1);
                    } else {
                        if !x.rig_client.is_empty() {
                            p.import_notes
                                .push(format!("Skipped additional rig client {name}."));
                            continue;
                        }
                        x.rig_client_manual = true;
                        x.rig_client = addr.clone();
                        if x.converter == 0 {
                            x.rig_if = num(&r["ifFreq"], 0.).round() as u64;
                        }
                    }
                    p.import_notes.push(format!(
                        "{name} {addr} imported with automatic connection and remote recording off."
                    ));
                }
                "radio" => {
                    channel += 1;
                    let device = match config["streams"][name]["sink"].as_str() {
                        Some("New Audio") => &new_speakers[name],
                        Some("Audio") => &speakers[name],
                        Some(_) => &Value::Null,
                        None if speakers[name].is_null() => &new_speakers[name],
                        None => &speakers[name],
                    };
                    if let Some(d) = device["device"].as_str().filter(|s| !s.is_empty()) {
                        let output = &mut p.settings.tuning.vfos[channel - 1].output;
                        *output = d.into();
                        if let Some(rate) = device["devices"][d]
                            .as_f64()
                            .filter(|r| r.fract() == 0. && (8000.0..=384000.).contains(r))
                        {
                            x.speaker_rates.insert(d.to_owned(), rate as u32);
                        }
                    }
                    let r = &net[name];
                    if r.is_object() && flag(&m["enabled"], true) {
                        p.import_notes
                            .push(format!("{name} audio route needs a local destination."));
                        let mut route = crate::stream::Route {
                            vfo: channel,
                            rate: num(&r["sampleRate"], 48000.).clamp(8000., 192000.) as u32,
                            udp: r["protocol"] != 0,
                            ..Default::default()
                        };
                        route.output.mono = !flag(&r["stereo"], false);
                        x.streams.push(route);
                    }
                }
                "iq_exporter" if matches!(iq[name]["mode"].as_str(), Some("VFO" | "Baseband")) => {
                    let r = &iq[name];
                    let mut route = crate::stream::Route {
                        vfo: if r["mode"] == "Baseband" {
                            0
                        } else {
                            p.settings.tuning.auxiliary(offset)
                        },
                        iq: true,
                        rate: num(&r["samplerate"], 48000.)
                            .clamp(8000., f64::from(crate::source::MAX_IQ_RATE))
                            as u32,
                        udp: r["protocol"] == "UDP",
                        ..Default::default()
                    };
                    route.packet = r["packetSize"]
                        .as_u64()
                        .filter(|n| (8..=65507).contains(n))
                        .unwrap_or(0) as usize;
                    route.output.connect = r["protocol"] == "TCP (Client)";
                    use crate::stream::Sample;
                    route.output.sample = match r["sampleType"].as_str() {
                        Some("Int8") => Sample::I8,
                        Some("Int16") => Sample::I16,
                        Some("Int32") => Sample::I32,
                        _ => Sample::F32,
                    };
                    x.streams.push(route);
                }
                "meteor_demodulator"
                | "atv_decoder"
                | "pager_decoder"
                | "pocsag_decoder"
                | "vor_receiver"
                | "dab_decoder"
                | "weather_sat_decoder"
                | "falcon9_decoder"
                | "kg_sstv_decoder"
                | "ryfi_decoder"
                | "m17_decoder" => {
                    let vfo = p.settings.tuning.auxiliary(offset);
                    if !flag(&m["enabled"], true) {
                        p.settings.tuning.vfos[vfo - 1].disabled = true;
                    }
                    if decoder == 0 {
                        x.decoder_vfo = vfo;
                        x.decoder_name = name.clone();
                    } else if let Some(job) = x.decoders.get_mut(decoder - 1) {
                        job.decoder_vfo = vfo;
                        job.name = name.clone();
                    }
                    if id == "meteor_demodulator" {
                        let oq = flag(&meteor[name]["oqpsk"], false);
                        let broken = flag(&meteor[name]["brokenModulation"], false);
                        if decoder == 0 {
                            x.oqpsk = oq;
                            x.meteor_broken = broken;
                        } else if let Some(d) = x.decoders.get_mut(decoder - 1) {
                            d.oqpsk = oq;
                            d.meteor_broken = broken;
                        }
                    }
                    decoder += 1;
                }
                _ => {}
            }
        }
    }
    sync_colors(&mut p.colors, p.settings.tuning.vfos.len());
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
// SDR++ pads ports to five digits. Accept older unpadded keys too.
fn endpoint<'a>(root: &'a Value, group: &str) -> Option<&'a Value> {
    let host = root["hostname"].as_str()?;
    let port = u16::try_from(root["port"].as_u64()?).ok()?;
    let entries = root[group].as_object()?;
    entries
        .get(&format!("{host}:{port:05}"))
        .or_else(|| entries.get(&format!("{host}:{port}")))
}

// Never transfer one receiver's settings to another by map iteration order.
fn selected_device(root: &Value) -> Result<&Value> {
    if root["devices"].is_null() {
        return Ok(root);
    }
    let map = root["devices"]
        .as_object()
        .context("Expected a receiver map")?;
    ensure!(map.len() <= 1024, "Too many devices");
    if map.is_empty() {
        return Ok(root);
    }
    let key = match &root["device"] {
        Value::String(s) => s.as_str(),
        Value::Null => "",
        _ => anyhow::bail!("Invalid receiver identifier"),
    };
    let item = if key.is_empty() {
        ensure!(
            map.len() == 1,
            "Choose a receiver in SDR++ before importing this profile"
        );
        map.values().next().unwrap()
    } else {
        map.get(key)
            .context("Selected receiver missing from profile. Select it again in SDR++")?
    };
    ensure!(item.is_object(), "Expected receiver settings");
    Ok(item)
}

fn import_source(
    c: &Value,
    s: &mut Settings,
    sibling: impl Fn(&str) -> Result<Value>,
) -> Result<()> {
    // Copy transport and sample details only. Addresses require explicit user entry.
    let src = &mut s.source;
    match c["source"].as_str().unwrap_or("") {
        "Audio" => {
            let root = sibling("audio_source_config.json")?;
            let name = root["device"].as_str().unwrap_or_default();
            src.kind = Input::Soundcard;
            src.address = name.to_owned();
            src.rate = num(&selected_device(&root)?["sampleRate"], 48000.) as u32;
            crate::source::validate_rate(src.rate)?;
        }
        "File" => {
            src.kind = Input::Wav;
            src.address.clear();
        }
        "SoapySDR" => {
            src.kind = Input::Soapy;
            src.address.clear();
            let root = sibling("soapy_source_config.json")?;
            let dev = selected_device(&root)?;
            src.rate = num(&dev["sampleRate"], 1024000.) as u32;
            src.hardware.rx_antenna = dev["antenna"].as_str().unwrap_or_default().into();
            src.hardware.rf_filter = dev["bandwidth"]
                .as_f64()
                .filter(|x| *x > 0.)
                .map(|x| x as u32);
            if !flag(&dev["agc"], false)
                && let Some(g) = dev["gains"].as_object()
            {
                src.hardware.stages = g
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
                    .collect();
            }
        }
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
        "SpyServer" => {
            src.kind = Input::Spyserver;
            let root = sibling("spyserver_config.json")?;
            if let Some(devices) = root["devices"].as_object() {
                ensure!(devices.len() <= 1024, "Too many SpyServer devices");
                for (key, dev) in devices {
                    let id = |name: &str| dev[name].as_u64().and_then(|v| u32::try_from(v).ok());
                    let format = match id("sampleBitDepthId") {
                        Some(0) => Some(Format::Cu8),
                        Some(1) => Some(Format::Cs16),
                        Some(2) => Some(Format::Cf32),
                        _ => None,
                    };
                    if key.len() <= 64 {
                        src.hardware.spy_profiles.insert(
                            key.clone(),
                            crate::source::SpyProfile {
                                gain: id("gainId"),
                                rate_id: id("sampleRateId"),
                                format,
                            },
                        );
                    }
                }
            }
        }
        "SDR++ Server" => {
            let v = sibling("sdrpp_server_source_config.json")?;
            src.kind = Input::Sdrpp;
            let opts = endpoint(&v, "servers").unwrap_or(&Value::Null);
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
            src.digital_agc = flag(&v["rtlAGC"], flag(&v["rtlAgc"], false));
            src.offset_tuning = flag(&v["offsetTuning"], false);
            if !flag(&v["tunerAGC"], flag(&v["tunerAgc"], false)) {
                src.hardware.rtl_gain_index = v["gainIndex"]
                    .as_u64()
                    .filter(|i| *i <= 28)
                    .map(|i| i as u8);
            }
            src.direct = match v["directSamplingMode"].as_u64() {
                Some(1) => crate::source::Direct::I,
                Some(2) => crate::source::Direct::Q,
                _ => Default::default(),
            };
        }
        name if native_key(name).is_some() => {
            let key = native_key(name).unwrap();
            let file = match key {
                "rfspace" => "rfspace_source",
                "spectran" => "spectran_http",
                "spectran-rtsa" => "spectran",
                "plutosdr" => "plutosdr_source",
                _ => key,
            };
            let root = sibling(&format!("{file}_config.json"))?;
            let dev =
                if key == "rfspace" && root["devices"].as_object().is_some_and(|d| !d.is_empty()) {
                    endpoint(&root, "devices")
                        .or_else(|| root["device"].as_str().and_then(|s| root["devices"].get(s)))
                        .context("RFspace settings do not match the selected receiver")?
                } else {
                    selected_device(&root)?
                };
            src.kind = Input::Native;
            src.address = if cfg!(target_os = "android") && key == "plutosdr" {
                "pluto-ip"
            } else {
                key
            }
            .into();
            let base = crate::native::DRIVERS
                .iter()
                .find(|d| d.0 == key)
                .context("Unknown driver")?
                .2;
            let device = dev;
            let selected_channel = device["channel"]
                .as_str()
                .filter(|_| key == "usrp")
                .and_then(|name| {
                    device["channels"]
                        .get(name)
                        .filter(|c| c.is_object())
                        .map(|c| (name, c))
                });
            if key == "usrp"
                && device["channels"]
                    .as_object()
                    .is_some_and(|m| !m.is_empty())
            {
                ensure!(
                    selected_channel.is_some(),
                    "USRP channel missing from selected receiver"
                );
            }
            let dev = selected_channel.map_or(device, |(_, c)| c);
            let rate = num(&dev["sampleRate"], num(&dev["samplerate"], base as f64)) as u32;
            src.rate = if crate::source::validate_rate(rate).is_ok() {
                rate
            } else {
                base
            };
            let val = |k: &str, max: u8| {
                dev[k]
                    .as_u64()
                    .filter(|v| *v <= max as u64)
                    .map(|v| v as u8)
            };
            let h = &mut src.hardware;
            if matches!(key, "bladerf" | "limesdr") {
                h.filter_preset = dev["bandwidth"]
                    .as_u64()
                    .and_then(|i| u16::try_from(i).ok());
            }
            match key {
                "dlcr" => {
                    h.clock_source = match dev["clockSource"].as_str() {
                        Some("external") => Some(crate::source::ClockSource::External),
                        Some("internal") => Some(crate::source::ClockSource::Onboard),
                        _ => None,
                    };
                    h.lna = val("lnaGain", 15);
                    h.vga = val("vgaGain", 15);
                    h.mixer = val("mixerGain", 15);
                }
                "spectran-rtsa" => {
                    h.rtsa_compression = val("usbCompression", 2).unwrap_or_default();
                    h.rtsa_agc = val("agcMode", 2).unwrap_or_default();
                    h.rtsa_preamp = flag(&dev["preAmp"], false);
                    h.amp = flag(&dev["amp"], false);
                    src.gain = dev["refLevel"].as_f64().map(|n| n.clamp(-100., 20.) as f32);
                }
                "hermes" => src.gain = dev["gain"].as_f64().map(|v| v.clamp(0., 60.) as f32),
                "kcsdr" => {
                    h.lna = val("attenuation", 31);
                    h.vga = val("gain", 31);
                    h.mixer = val("extGain", 31);
                }
                "perseus" => {
                    h.amp = flag(&dev["preamp"], false);
                    h.preselector = flag(&dev["preselector"], false);
                    h.dither = flag(&dev["dithering"], false);
                    h.lna = val("attenuation", 30).filter(|a| a % 10 == 0);
                }
                "plutosdr" => {
                    use crate::source::GainMode;
                    h.gain_mode = match dev["gainMode"].as_str() {
                        Some("manual") => Some(GainMode::Manual),
                        Some("fast_attack") => Some(GainMode::Fast),
                        Some("slow_attack") => Some(GainMode::Slow),
                        Some("hybrid") => Some(GainMode::Hybrid),
                        _ => None,
                    };
                    if h.gain_mode == Some(GainMode::Manual) {
                        src.gain = dev["gain"].as_f64().map(|g| g.clamp(-3., 73.) as f32);
                    }
                    h.rf_filter = dev["bandwidth"]
                        .as_f64()
                        .filter(|x| (200000.0..=56000000.0).contains(x))
                        .map(|x| x as u32);
                }
                "hackrf" => {
                    h.lna = val("lnaGain", 40).filter(|g| g % 8 == 0);
                    h.vga = val("vgaGain", 62).filter(|g| g % 2 == 0);
                    h.amp = flag(&dev["amp"], false);
                }
                "airspy" | "hydrasdr" => {
                    use crate::source::{LINEAR, MANUAL, SENSITIVE};
                    h.antenna = val("port", 2);
                    match val("gainMode", 2).unwrap_or(if dev["linearGain"].is_number() {
                        LINEAR
                    } else {
                        MANUAL
                    }) {
                        SENSITIVE => h.sensitivity = Some(val("sensitiveGain", 21).unwrap_or(0)),
                        LINEAR => src.gain = val("linearGain", 21).map(f32::from),
                        MANUAL => {
                            h.lna = val("lnaGain", 15);
                            h.mixer = val("mixerGain", 15);
                            h.vga = Some(val("vgaGain", 15).unwrap_or(0));
                            h.lna_agc = flag(&dev["lnaAgc"], false);
                            h.mixer_agc = flag(&dev["mixerAgc"], false);
                        }
                        _ => unreachable!(),
                    }
                }
                "airspyhf" => {
                    h.amp = flag(&dev["lna"], false);
                    h.hf_agc_high = val("agcMode", 2) == Some(2);
                    h.lna = if val("agcMode", 2).unwrap_or(0) == 0 {
                        val("attenuation", 8)
                    } else {
                        None
                    };
                }
                "sdrplay" => {
                    // SDR++ identifies RSPs by "model (serial)" in both keys.
                    if let Some(name) = root["device"].as_str()
                        && root["devices"].get(name).is_some_and(Value::is_object)
                        && let Some((_, serial)) =
                            name.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
                        && (1..64).contains(&serial.len())
                        && serial
                            .bytes()
                            .all(|b| b.is_ascii_graphic() && !matches!(b, b'(' | b')'))
                    {
                        h.serial = serial.into();
                    }
                    h.lna = val("lnaGain", 27);
                    h.vga = val("ifGain", 59).filter(|v| *v >= 20);
                    h.if_agc = flag(&dev["agc"], false);
                    h.if_mode = val("ifModeId", 6).unwrap_or(0);
                    if h.if_mode == 0 {
                        h.rf_filter =
                            val("bwMode", 7).map(|i| crate::source::RSP_BW[usize::from(i)]);
                    }
                    if let Some((_, _, _, rate)) = h.low_if() {
                        src.rate = rate
                    }
                    let ms = |key: &str, default: u16| {
                        dev[key]
                            .as_u64()
                            .and_then(|x| u16::try_from(x).ok())
                            .unwrap_or(default)
                    };
                    h.agc.attack = ms("agcAttack", 500);
                    h.agc.decay = ms("agcDecay", 500);
                    h.agc.delay = ms("agcDecayDelay", 200);
                    h.agc.threshold = val("agcDecayThreshold", 100).unwrap_or(5).into();
                    h.agc.set_point = dev["agcSetPoint"]
                        .as_i64()
                        .filter(|n| (-60..=-20).contains(n))
                        .unwrap_or(-30) as i32;
                    h.notch = flag(&dev["fmmwNotch"], flag(&dev["fmmwnotch"], false));
                    h.dab_notch = flag(&dev["dabNotch"], false);
                    if root["device"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains("rspduo")
                    {
                        h.channel = u8::from(val("antenna", 2) == Some(2));
                        h.high_z = val("antenna", 2) == Some(1);
                    } else {
                        h.antenna = val("antenna", 2);
                    }
                }
                "fobossdr" => {
                    h.lna = val("lnaGain", 3).map(|i| i.max(1));
                    h.vga = val("vgaGain", 31);
                    h.antenna = match dev["port"].as_str() {
                        Some("hf1") => Some(1),
                        Some("hf2") => Some(2),
                        _ => None,
                    };
                    h.clock_source = match dev["clkSrc"].as_str() {
                        Some("internal") => Some(crate::source::ClockSource::Onboard),
                        Some("external") => Some(crate::source::ClockSource::External),
                        _ => None,
                    };
                }
                "rfspace" => {
                    h.antenna = match dev["rfPort"].as_str() {
                        Some("Port 1") => Some(0),
                        Some("Port 2") => Some(1),
                        _ => val("rfPort", 1),
                    };
                    src.gain = dev["gain"].as_f64().map(|x| x.clamp(-30., 0.) as f32);
                }
                "limesdr" => {
                    h.channel = val("channel", 1).unwrap_or_default();
                    h.antenna = match dev["antenna"].as_str() {
                        Some("NONE") => Some(0),
                        Some("LNAH") => Some(1),
                        Some("LNAL") => Some(2),
                        Some("LNAW") => Some(3),
                        _ => val("antenna", 15),
                    };
                    src.gain = dev["gain"].as_f64().map(|g| g.clamp(0., 73.) as f32);
                    h.lime_db = src.gain.is_some();
                }
                "usrp" => {
                    // Map a named subdevice by its UHD slot at open, never by JSON key order.
                    if let Some((name, _)) = selected_channel
                        && let Some((_, slot)) = name.rsplit_once(" [")
                        && let Some(slot) = slot.strip_suffix(']')
                        && slot.len() <= 64
                        && slot.contains(',')
                        && !slot.contains('\0')
                    {
                        h.uhd_slot = slot.to_owned();
                    }
                    h.channel = device["channel"]
                        .as_u64()
                        .filter(|i| *i < 32)
                        .unwrap_or_default() as u8;
                    let field = |k: &str| {
                        dev[k]
                            .as_str()
                            .filter(|s| s.len() <= 128 && !s.contains('\0'))
                            .unwrap_or_default()
                            .to_owned()
                    };
                    h.rx_antenna = field("antenna");
                    h.uhd_clock = field("clock");
                    h.rf_filter = dev["bandwidth"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| *n > 0);
                    src.gain = dev["gain"].as_f64().map(|x| x.clamp(-100., 150.) as f32);
                }
                "bladerf" => {
                    h.channel = val("channelId", 1).unwrap_or_default();
                    use crate::source::GainMode;
                    h.gain_mode = match dev["gainMode"].as_str() {
                        Some("Manual" | "manual") => Some(GainMode::Manual),
                        Some("Fast Attack" | "fast_attack") => Some(GainMode::Fast),
                        Some("Slow Attack" | "slow_attack") => Some(GainMode::Slow),
                        Some("Hybrid" | "hybrid") => Some(GainMode::Hybrid),
                        _ => None,
                    };
                    use crate::source::ClockSource;
                    h.clock_source = match dev["clock"].as_str() {
                        Some("onboard") => Some(ClockSource::Onboard),
                        Some("external") => Some(ClockSource::External),
                        _ => None,
                    };
                    src.gain = dev["overallGain"]
                        .as_f64()
                        .map(|x| x.clamp(-15., 60.) as f32)
                }
                _ => {}
            }
        }
        _ => {}
    }
    Ok(())
}
fn native_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "Airspy" => "airspy",
        "Airspy HF+" => "airspyhf",
        "HydraSDR" => "hydrasdr",
        "HackRF" => "hackrf",
        "SDRplay" => "sdrplay",
        "FobosSDR" => "fobossdr",
        "RFspace" => "rfspace",
        "Hermes" => "hermes",
        "LimeSDR" => "limesdr",
        "BladeRF" | "bladeRF" => "bladerf",
        "PlutoSDR" => "plutosdr",
        "USRP" => "usrp",
        "RFNM" => "rfnm",
        "Perseus" => "perseus",
        "Spectran HTTP" => "spectran",
        "Dragon Labs" => "dlcr",
        "Spectran" => "spectran-rtsa",
        "SDDC" => "sddc",
        "Harogic" => "harogic",
        "KCSDR" => "kcsdr",
        _ => return None,
    })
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
        if !rtl["devices"].is_null() {
            let dev = selected_device(rtl)?;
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
    s.fft_fps = num(&c["fftRate"], 33.).clamp(1., crate::engine::MAX_FPS as f64) as u32;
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
    p.full_waterfall_update = flag(&c["fullWaterfallUpdate"], true);
    p.waterfall = flag(&c["showWaterfall"], true);
    p.scale = num(&c["uiScale"], 1.).clamp(0.75, 4.) as f32;
    p.menu_width = num(&c["menuWidth"], 294.).clamp(240., 16384.) as f32;
    p.show_menu = flag(&c["showMenu"], p.show_menu);
    p.lock_menu = flag(&c["lockMenuOrder"], p.lock_menu);
    p.split = (num(&c["fftHeight"], 300.) / num(&c["windowSize"]["h"], 720.).max(1.))
        .clamp(0.1, 0.9) as f32;
    p.floor = num(&c["min"], -100.).clamp(-160., -10.) as f32;
    p.range = (num(&c["max"], 0.) as f32 - p.floor).clamp(10., -p.floor);
    let (plans, palettes) = assets::load();
    p.plan = plans
        .iter()
        .position(|b| c["bandPlan"] == b.name)
        .unwrap_or(p.plan);
    p.palette = palettes
        .iter()
        .position(|b| c["colorMap"] == b.name)
        .unwrap_or(p.palette);
    if let Some(map) = c["bandColors"].as_object() {
        for (name, value) in map.iter().take(512) {
            if let Some(hex) = value.as_str()
                && let Ok(color) = egui::Color32::from_hex(hex)
            {
                p.band_colors
                    .insert(name.clone(), color.to_srgba_unmultiplied());
            }
        }
    }
    p.band_pos = if flag(&c["bandPlanEnabled"], true) {
        num(&c["bandPlanPos"], 0.).clamp(0., 1.) as u8
    } else {
        2
    };
    p.order.clear();
    let mut names = vec![];
    let mut recorders = Vec::new();
    let mut decoders = Vec::new();
    let mut decoder_names = Vec::new();
    if let Some(modules) = c["moduleInstances"].as_object() {
        for (name, m) in modules {
            let id = m["module"].as_str().or(m.as_str()).unwrap_or("");
            // Keep radio indexing identical in both passes, including disabled entries.
            if id != "radio" && decoder_kind(id).is_none() && !flag(&m["enabled"], true) {
                if id == "recorder" {
                    recorders.push(name.as_str());
                    p.import_notes.push(format!(
                        "{name} (recorder) kept stopped. Automatic recording stays off."
                    ));
                } else {
                    p.import_notes
                        .push(format!("Skipped {name} ({id}) because it was disabled."));
                }
                continue;
            }
            if let Some(kind) = decoder_kind(id) {
                decoders.push(kind);
                decoder_names.push(name.as_str());
                if !flag(&m["enabled"], true) {
                    p.import_notes.push(format!("{name} stays disabled."));
                }
                p.import_notes.push(format!("{name} ({id}) uses the built-in decoder. Check its settings and choose output paths locally."));
                continue;
            }
            match id {
                "radio" => names.push(name.as_str()),
                "recorder" => recorders.push(name.as_str()),
                "frequency_manager" => p.import_notes.push(format!("{name} uses the shared bookmark library.")),
                "iq_exporter" => p.import_notes.push(format!("{name} needs a local output destination.")),
                "scanner"|"rigctl_client"|"rigctl_server"=>{},
                "discord_integration" =>
                    p.import_notes.push(format!("Skipped {name} ({id}). Configure the built-in tool locally.")),
                _ if id.ends_with("_source") || id.ends_with("_sink") =>
                    p.import_notes.push(format!("{name} ({id}) uses shared device settings. Separate plugin state was omitted.")),
                _ if p.instances.import_companion(id,name) => p.import_notes.push(format!("{name} ({id}) imported as a disabled SDR++ module. Review before enabling.")),
                _ => p.import_notes.push(format!("Skipped {name} ({id}). No supported module mapping.")),
            }
        }
    }
    if let Some((first, rest)) = decoders.split_first() {
        s.extra.decoder = *first;
        s.extra.decoder_name = decoder_names[0].to_owned();
        let enabled = |i: usize| flag(&c["moduleInstances"][decoder_names[i]]["enabled"], true);
        s.extra.decoder_disabled = !enabled(0);
        for (index, kind) in rest.iter().enumerate() {
            let mut p = crate::options::DecoderProfile::capture(&s.extra);
            p.decoder = *kind;
            p.name = decoder_names[index + 1].to_owned();
            p.enabled = enabled(index + 1);
            s.extra.decoders.push(p);
        }
    }
    let recorder = recorders.first().copied().unwrap_or("Recorder");
    // A missing table is a legacy single-radio profile. An explicit table
    // with no radios needs only the inactive slot used by the spectrum view.
    let spectrum_only = names.is_empty() && c["moduleInstances"].is_object();
    if names.is_empty() {
        names.push("Radio");
    }
    sync_colors(&mut p.colors, names.len());
    if let Some(menu) = c["menuElements"].as_array() {
        for entry in menu {
            let name = entry["name"].as_str().unwrap_or("");
            let key = names
                .iter()
                .position(|&n| n == name)
                .map(|i| format!("radio{i}"))
                .or_else(|| {
                    recorders
                        .iter()
                        .position(|&n| n == name)
                        .map(|i| format!("recorder{i}"))
                })
                .or_else(|| {
                    decoder_names
                        .iter()
                        .position(|&n| n == name)
                        .map(|i| format!("decoder{i}"))
                });
            let instance = key.is_some();
            if let Some(key) = key
                && !p.instance_open.contains_key(&key)
            {
                p.instance_open
                    .insert(key.clone(), flag(&entry["open"], true));
                p.instance_order.push(key);
                p.separate_panels = true;
            }
            let id = match name {
                "Source" => 0,
                "Recorder" => 2,
                "Scanner" => 3,
                "Frequency Manager" => 4,
                "Display" | "Band Plan" | "Theme" | "VFO Color" => 5,
                "Module Manager" => 8,
                _ if decoder_names.contains(&name) => 7,
                "Sinks" | "Rigctl Server" => 6,
                "Radio" => 1,
                _ if names.contains(&name) => 1,
                _ if recorders.contains(&name) => 2,
                _ => {
                    p.import_notes
                        .push(format!("Skipped menu entry {name}. No matching section."));
                    continue;
                }
            };
            if !instance {
                let key = format!("panel{id}");
                if !p.instance_order.contains(&key) {
                    p.instance_order.push(key);
                } else {
                    p.import_notes
                        .push(format!("{name} shares a section with another menu entry."));
                }
            }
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
        if spectrum_only {
            s.tuning.vfos.push(Vfo {
                disabled: true,
                ..Default::default()
            });
            continue;
        }
        let r = &radios[name];
        let stream = &c["streams"][name];
        let mode = *bookmarks::MODES
            .get(r["selectedDemodId"].as_u64().unwrap_or(1) as usize)
            .context("Unsupported SDR++ mode")?;
        let mode_config = |mode: Mode| {
            if mode == Mode::NFM && r["FM"].is_object() {
                &r["FM"]
            } else {
                &r[format!("{mode:?}")]
            }
        };
        for mode in Mode::ALL {
            if let Some(bw) = mode_config(mode)["bandwidth"].as_f64() {
                ensure!(
                    bw == 0.
                        || (mode.min_bandwidth() as f64..=mode.max_bandwidth() as f64)
                            .contains(&bw),
                    "{name} has a {bw} Hz {mode:?} filter. Choose {} to {} Hz before importing",
                    mode.min_bandwidth(),
                    mode.max_bandwidth()
                );
            }
        }
        let parse_mode = |mode: Mode| {
            let m = mode_config(mode);
            let mut v = Vfo {
                mode,
                ..Default::default()
            };
            v.offset = num(&c["vfoOffsets"][name], 0.).round() as i32;
            v.name = name.into();
            v.volume = stream["volume"]
                .as_f64()
                .map(|a| a.clamp(0., 1.).powi(2) as f32)
                .unwrap_or(v.volume);
            v.muted = flag(&stream["muted"], false);
            let width = num(&m["bandwidth"], 0.);
            v.bandwidth = if width == 0. {
                mode.bandwidth()
            } else {
                width.round() as u32
            };
            v.fm_follow_bandwidth = true;
            v.raw_rate_lock = true;
            v.sync_raw_width();
            v.snap_hz = num(&m["snapInterval"], 0.).clamp(0., 1e6) as u32;
            let squelch = m["squelchMode"].as_str();
            if mode == Mode::NFM {
                v.ctcss = match squelch {
                    Some("ctcss_decode") => Some(0),
                    Some("ctcss_mute") => match m["ctcssTone"].as_i64() {
                        Some(-1) | None => Some(crate::filters::ANY_TONE),
                        // SDR++ stores the nearest whole Hz multiplied by ten.
                        Some(t) => crate::filters::TONES
                            .iter()
                            .copied()
                            .find(|&f| i64::from(f) == t)
                            .or_else(|| {
                                crate::filters::TONES
                                    .iter()
                                    .copied()
                                    .find(|&f| i64::from((f + 5) / 10) * 10 == t)
                            }),
                    },
                    _ => None,
                };
            }
            if matches!(squelch, Some("power" | "level"))
                || (squelch.is_none() && flag(&m["squelchEnabled"], false))
            {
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
            v.pitch = num(&m["tone"], v.pitch as f64).clamp(200., 1800.) as u32;
            v.carrier_agc = flag(&m["carrierAgc"], false);
            // Upstream stores inverse time in Hz, our envelopes use milliseconds.
            if let Some(k) = m["agcAttack"].as_f64().filter(|&k| k > 0.) {
                v.attack_ms = (1000. / k).clamp(0.1, 500.) as f32;
            }
            if let Some(k) = m["agcDecay"].as_f64().filter(|&k| k > 0.) {
                v.decay_ms = (1000. / k).clamp(1., 5000.) as f32;
            }
            use crate::filters::NrPreset;
            v.nr_preset = match (mode, m["fmifnrPreset"].as_str()) {
                (Mode::WFM, _) => NrPreset::Broadcast,
                (_, Some("Narrow Band")) => NrPreset::Narrow,
                (_, Some("NOAA APT")) => NrPreset::NoaaApt,
                (_, Some("Voice")) => NrPreset::Voice,
                _ => NrPreset::Custom,
            };
            if flag(&m["FMIFNREnabled"], false) {
                v.fm_nr = if v.nr_preset == NrPreset::Custom {
                    100
                } else {
                    v.nr_preset.strength()
                };
            }
            v
        };
        let mut v = parse_mode(mode);
        v.disabled = !flag(&c["moduleInstances"][name]["enabled"], true);
        p.separate_panels |= v.disabled;
        for other in Mode::ALL {
            if other != mode && mode_config(other).is_object() {
                v.modes.insert(
                    format!("{other:?}"),
                    crate::dsp::ModeSettings::capture(&parse_mode(other)),
                );
            }
        }
        s.tuning.vfos.push(v);
    }
    let r = &rec[recorder];
    s.extra.recorder_name = recorder.into();
    p.record_baseband = r["mode"] == 0;
    if let Some(pattern) = recorder_template(r)? {
        p.record_template = pattern;
    }
    p.record_utc = r["timezone"] == "utc";
    let options_for = |r: &Value| {
        use crate::sink::Encoding;
        let mut opt = crate::sink::RecordOptions {
            vfo: names.iter().position(|name| r["audioStream"] == **name),
            mono: !flag(&r["stereo"], true),
            skip_silence: flag(&r["ignoreSilence"], false),
            ..Default::default()
        };
        if let Some(vol) = r["audioVolume"].as_f64() {
            opt.muted = vol <= 0.;
            if !opt.muted {
                let amplitude = vol.min(1.).powi(2);
                opt.gain_db = (20. * amplitude.log10()).max(-120.) as f32;
            }
        }
        let encoding = match r["sampleType"].as_u64() {
            Some(0) => Some(Encoding::Pcm8),
            Some(1) => Some(Encoding::Pcm16),
            Some(2) => Some(Encoding::Pcm32),
            Some(3) => Some(Encoding::Float32),
            _ => None,
        };
        if let Some(fmt) = encoding {
            opt.audio = fmt;
            opt.iq = fmt;
        }
        opt
    };
    s.recording = options_for(r);
    for name in recorders.into_iter().skip(1) {
        let r = &rec[name];
        let options = options_for(r);
        s.extra.recorders.push(crate::options::RecorderProfile {
            name: name.into(),
            template: recorder_template(r)?.unwrap_or_else(|| p.record_template.clone()),
            utc: r["timezone"] == "utc",
            baseband: r["mode"] == 0,
            options,
            ..Default::default()
        });
    }
    Ok(p)
}
fn recorder_template(r: &Value) -> Result<Option<String>> {
    let Some(pattern) = r["nameTemplate"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    ensure!(
        pattern.len() <= 255 && !pattern.contains(['{', '}']),
        "Invalid recorder template"
    );
    let mut name = pattern.to_owned();
    for (token, field) in [
        ("$t", "{type}"),
        ("$f", "{hz}Hz"),
        ("$h", "{hour}"),
        ("$m", "{minute}"),
        ("$s", "{second}"),
        ("$d", "{day}"),
        ("$M", "{month}"),
        ("$y", "{year}"),
        ("$r", "{mode}"),
    ] {
        name = name.replace(token, field);
    }
    if !name.to_lowercase().ends_with(".wav") {
        name.push_str(".wav");
    }
    crate::sink::recording_name(
        &name,
        true,
        false,
        &Default::default(),
        std::time::UNIX_EPOCH,
    )?;
    Ok(Some(name))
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

#[test]
fn real_profile_names_and_more_than_eight_channels() -> Result<()> {
    use serde_json::json;
    let folder = std::env::temp_dir().join(format!(
        "sdr-rs-profile-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&folder)?;
    let mut c = json!({"source":"HackRF","frequency":99900000,"moduleInstances":{"Weather":{"module":"meteor_demodulator"}}});
    for i in 0..12 {
        c["moduleInstances"][format!("Radio{i:02}")] = json!({"module":"radio"});
    }
    let write = |name: &str, v: Value| fs::write(folder.join(name), v.to_string());
    c["vfoOffsets"] = json!({"Weather":58000,"Wide":-50000});
    c["moduleInstances"]["Wide"] = json!({"module":"iq_exporter"});
    write(
        "iq_exporter_config.json",
        json!({"Wide":{"mode":"VFO","samplerate":48000,"packetSize":1024}}),
    )?;
    c["streams"] = json!({"Radio00":{"volume":0.5,"sink":"New Audio"},"Radio01":{"volume":0.0,"sink":"Audio"}});
    write(
        "new_audio_sink_config.json",
        json!({"Radio00":{"device":"USB","devices":{"USB":96000.0}}}),
    )?;
    write(
        "audio_sink_config.json",
        json!({"Radio01":{"device":"Desk","devices":{"Desk":44100}}}),
    )?;
    write("config.json", c)?;
    write(
        "hackrf_config.json",
        json!({"device":"demo","devices":{"demo":{"sampleRate":8000000,"biasT":true,"lnaGain":24,"vgaGain":32}}}),
    )?;
    write(
        "network_sink_config.json",
        json!({"Radio11":{"hostname":"localhost","listening":true,"sampleRate":24000}}),
    )?;
    write(
        "meteor_demodulator_config.json",
        json!({"Weather":{"brokenModulation":true}}),
    )?;
    let list = |n: u64| json!({"selectedList":"FM","lists":{"FM":{"bookmarks":{"Radio":{"frequency":n,"mode":1,"bandwidth":180000}}}}});
    write("frequency_manager_config.json", list(99900000))?;
    write("frequency_manager.json", list(95000000))?;
    let p = load(&folder)?;
    assert_eq!(p.library.current().items[0].hz, 99900000);
    assert_eq!(p.settings.tuning.vfos[0].volume, 0.25);
    assert_eq!(p.settings.tuning.vfos[1].volume, 0.);
    assert_eq!(p.settings.tuning.vfos[0].output, "USB");
    assert_eq!(p.settings.tuning.vfos[1].output, "Desk");
    assert_eq!(p.settings.extra.speaker_rates["USB"], 96000);
    assert_eq!(p.settings.extra.speaker_rates["Desk"], 44100);
    assert_eq!(p.settings.extra.decoder_name, "Weather");
    assert_eq!(p.settings.extra.streams[1].packet, 1024);
    assert_eq!(p.settings.tuning.vfos.len(), 14);
    assert_eq!(p.colors.len(), 14);
    assert_eq!(p.settings.extra.decoder_vfo, 13);
    assert_eq!(p.settings.extra.streams[1].vfo, 14);
    assert!(p.settings.tuning.vfos[12..].iter().all(|v| v.auxiliary));
    assert_eq!(p.settings.tuning.vfos[12].offset, 58000);
    assert_eq!(p.settings.tuning.vfos[13].offset, -50000);
    assert_eq!(p.settings.extra.streams[0].vfo, 12);
    assert!(p.settings.extra.streams[0].output.address.is_empty());
    assert!(p.settings.extra.meteor_broken);
    assert_eq!(p.settings.source.hardware.lna, Some(24));
    assert!(!p.settings.source.bias_tee);
    fs::write(folder.join("frequency_manager_config.json"), b"{")?;
    assert!(load(&folder).is_err());
    fs::remove_file(folder.join("frequency_manager_config.json"))?;
    assert_eq!(load(&folder)?.library.current().items[0].hz, 95000000);
    fs::remove_dir_all(folder)?;
    Ok(())
}

#[test]
fn imports_only_active_air_gain_controls() {
    use serde_json::json;
    for name in ["Airspy", "HydraSDR"] {
        for mode in 0..3 {
            let mut s = Settings::default();
            import_source(&json!({"source":name}), &mut s, |_| {
                Ok(json!({
                    "device":"A","devices":{"A":{"gainMode":mode,"sensitiveGain":13,"linearGain":9,
                        "lnaGain":5,"mixerGain":7,"vgaGain":11,"lnaAgc":true,"mixerAgc":false}}
                }))
            })
            .unwrap();
            let h = s.source.hardware;
            assert_eq!(h.air_mode(), mode);
            assert_eq!(h.sensitivity, (mode == 0).then_some(13));
            assert_eq!(s.source.gain, (mode == 1).then_some(9.));
            assert_eq!(
                [h.lna, h.mixer, h.vga],
                [5, 7, 11].map(|g| (mode == 2).then_some(g))
            );
            assert_eq!(h.lna_agc, mode == 2);
            assert!(!h.mixer_agc);
        }
    }
}

#[test]
fn upstream_fm_and_tcp_settings() -> Result<()> {
    use serde_json::json;
    let config = json!({"frequency":99900000,"source":"RTL-TCP","moduleInstances":{"Voice":{"module":"radio"}}});
    for (key, code, expect) in [
        ("ctcss_decode", 0, Some(0)),
        ("ctcss_mute", -1, Some(crate::filters::ANY_TONE)),
        ("ctcss_mute", 890, Some(885)),
        ("power", 0, None),
    ] {
        let radio = json!({"Voice":{"selectedDemodId":0,"FM":{"bandwidth":13500,"snapInterval":5000,"squelchMode":key,"ctcssTone":code,"squelchLevel":-65}}});
        let mut p = convert(&config, &radio, &Value::Null, &Value::Null)?;
        let v = &p.settings.tuning.vfos[0];
        assert_eq!((v.bandwidth, v.snap_hz, v.ctcss), (13500, 5000, expect));
        if key == "power" {
            assert_eq!(v.squelch, -65.);
        }
        import_source(&config, &mut p.settings, |_| {
            Ok(json!({"rtlAGC":true,"offsetTuning":true,"gainIndex":12,"tunerAGC":false}))
        })?;
        p.settings.validate()?;
        let s = p.settings.source;
        assert!(s.digital_agc && s.offset_tuning);
        assert_eq!(s.hardware.rtl_gain_index, Some(12));
    }
    Ok(())
}

#[test]
fn selected_sdrplay_serial_and_tuner() -> Result<()> {
    use serde_json::json;
    let mut s = Settings::default();
    import_source(&json!({"source":"SDRplay"}), &mut s, |file| {
        assert_eq!(file, "sdrplay_config.json");
        Ok(json!({"device":"RSPduo (ABC123)", "devices":{
            "RSP1 (A)": {"antenna":0},
            "RSPduo (ABC123)": {"antenna":2, "ifGain":35}
        }}))
    })?;
    assert_eq!(s.source.hardware.serial, "ABC123");
    assert_eq!(s.source.hardware.channel, 1);
    assert_eq!(s.source.hardware.vga, Some(35));
    Ok(())
}

#[test]
fn selected_receiver_channel_settings() -> Result<()> {
    use serde_json::json;
    let import = |name: &str, device: Value| -> Result<_> {
        let mut s = Settings::default();
        import_source(&json!({"source":name}), &mut s, |_| {
            Ok(json!({"device":"selected","devices":{"other":{}, "selected":device}}))
        })?;
        Ok(s.source)
    };
    let b = import(
        "BladeRF",
        json!({"channelId":1,"overallGain":23,"biasT":true,"bandwidth":3}),
    )?;
    assert_eq!(
        (b.hardware.channel, b.gain, b.bias_tee),
        (1, Some(23.), false)
    );
    assert_eq!(b.hardware.filter_preset, Some(3));
    let l = import(
        "LimeSDR",
        json!({"channel":1,"antenna":"LNAW","gain":32,"bandwidth":5}),
    )?;
    assert_eq!(l.hardware.filter_preset, Some(5));
    assert_eq!(
        (
            l.hardware.channel,
            l.hardware.antenna,
            l.gain,
            l.hardware.lime_db
        ),
        (1, Some(3), Some(32.), true)
    );
    let u = import(
        "USRP",
        json!({"channel":"B210 [A,B]","channels":{"B210 [A,A]":{"gain":12},"B210 [A,B]":{"samplerate":4000000,"clock":"external","antenna":"RX2","gain":19,"bandwidth":3500000}}}),
    )?;
    assert_eq!(
        (u.rate, u.gain, u.hardware.rf_filter),
        (4000000, Some(19.), Some(3500000))
    );
    assert_eq!(
        (
            u.hardware.uhd_slot.as_str(),
            u.hardware.uhd_clock.as_str(),
            u.hardware.rx_antenna.as_str()
        ),
        ("A,B", "external", "RX2")
    );
    assert_eq!(import("LimeSDR", json!({"channel":8}))?.hardware.channel, 0);
    assert_eq!(
        import("SDRplay", json!({"bwMode":3}))?.hardware.rf_filter,
        Some(1536000)
    );
    Ok(())
}

#[test]
fn restores_inactive_fm_and_recorders() -> Result<()> {
    use serde_json::json;
    let mut p = convert(
        &json!({"frequency":100000000,"moduleInstances":{"Radio":{"module":"radio"},"First":{"module":"recorder"},"Other":{"module":"recorder"}}}),
        &json!({"Radio":{"selectedDemodId":1,"FM":{"bandwidth":13500,"snapInterval":6250,"FMIFNREnabled":true,"fmifnrPreset":"Narrow Band"},"CW":{"tone":950},"AM":{"agcAttack":50,"agcDecay":5,"carrierAgc":true}}}),
        &Value::Null,
        &json!({"First":{"sampleType":3},"Other":{"sampleType":2,"audioVolume":0.5}}),
    )?;
    let s = &mut p.settings;
    let v = &mut s.tuning.vfos[0];
    v.set_mode(Mode::NFM);
    assert_eq!((v.bandwidth, v.snap_hz, v.fm_nr), (13500, 6250, 90));
    v.set_mode(Mode::CW);
    assert_eq!(v.pitch, 950);
    v.set_mode(Mode::AM);
    assert_eq!((v.attack_ms, v.decay_ms, v.carrier_agc), (20., 200., true));
    assert_eq!(s.recording.audio, crate::sink::Encoding::Float32);
    assert_eq!(
        s.extra.recorders[0].options.iq,
        crate::sink::Encoding::Pcm32
    );
    import_source(&json!({"source":"Audio"}), s, |_| {
        Ok(json!({"device":"Line","devices":{"Line":{"sampleRate":96000}}}))
    })?;
    assert_eq!(s.source.kind, Input::Soundcard);
    assert_eq!((s.source.address.as_str(), s.source.rate), ("Line", 96000));
    Ok(())
}

#[test]
fn recorder_import_preserves_names_levels_mode_and_template() -> Result<()> {
    use serde_json::json;
    let c = json!({"frequency":99900000,"moduleInstances":{"FM":{"module":"radio"},"A":{"module":"recorder"},"B":{"module":"recorder"}}});
    let r = json!({"A":{"mode":0,"audioVolume":0.0,"nameTemplate":"$t_$f_$h-$m-$s_$d-$M-$y_$r","timezone":"utc"},
        "B":{"mode":1,"audioStream":"FM","audioVolume":0.5,"nameTemplate":"$r_$f"}});
    let p = convert(&c, &Value::Null, &Value::Null, &r)?;
    assert!(p.record_baseband && p.record_utc && p.settings.recording.muted);
    let file = std::env::temp_dir().join(format!("sdr-rs-import-muted-{}.wav", std::process::id()));
    let mut writer = crate::sink::Recorders::default();
    writer.configure(
        crate::sink::Paths {
            audio: Some(file.clone()),
            ..Default::default()
        },
        1024000,
        p.settings.recording,
    )?;
    writer.write(&[], &[[0.75, -0.25]; 16])?;
    writer.set(Default::default(), 1024000)?;
    let samples = hound::WavReader::open(&file)?
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()?;
    fs::remove_file(file)?;
    assert_eq!(samples, vec![0; 32]);
    assert_eq!(p.settings.extra.recorder_name, "A");
    let n = crate::sink::recording_name(
        &p.record_template,
        p.record_utc,
        false,
        &p.settings,
        std::time::UNIX_EPOCH,
    )?;
    assert_eq!(n, "baseband_99900000Hz_00-00-00_01-01-1970_IQ.wav");
    let job = &p.settings.extra.recorders[0];
    assert!(!job.baseband && !job.enabled && !job.options.muted);
    assert_eq!(job.name, "B");
    assert_eq!(job.template, "{mode}_{hz}Hz.wav");
    assert_eq!(job.options.vfo, Some(0));
    assert!((job.options.gain_db + 12.0412).abs() < 0.001);
    assert!(recorder_template(&json!({"nameTemplate":"../out"})).is_err());
    Ok(())
}

#[test]
fn stale_and_ambiguous_devices_never_inherit_gain() {
    use serde_json::json;
    for dev in [
        json!({"device":"removed","devices":{"A":{}}}),
        json!({"devices":{"A":{},"B":{}}}),
        json!({"devices":{"A":12}}),
        json!({"device":false,"devices":{"A":{}}}),
    ] {
        assert!(
            convert(
                &json!({"source":"RTL-SDR"}),
                &Value::Null,
                &dev,
                &Value::Null
            )
            .is_err()
        );
        for name in ["SoapySDR", "SDRplay", "Audio"] {
            assert!(
                import_source(&json!({"source":name}), &mut Settings::default(), |_| Ok(
                    dev.clone()
                ))
                .is_err()
            );
        }
    }
    let dev = json!({"device":"B","devices":{"A":{"gain":33},"B":{"gain":10}}});
    assert_eq!(selected_device(&dev).unwrap()["gain"], 10);
}

pub(super) fn summary(current: &Preferences, next: &Preferences) -> String {
    let counts = |p: &Preferences| {
        (
            p.settings.tuning.vfos.len(),
            p.library.lists.len(),
            p.library.lists.iter().map(|l| l.items.len()).sum::<usize>(),
        )
    };
    let (a, b, c) = counts(current);
    let (d, e, f) = counts(next);
    let cfg = &next.settings;
    let mut message = format!(
        "Replace {a} channels, {b} lists and {c} bookmarks with {d} channels, {e} lists and {f} bookmarks.\n{:?}, {} S/s, {} Hz. {} stream routes.\nSkipped plugin paths, automatic recording, stream destinations and bias power.",
        cfg.source.kind,
        cfg.source.rate,
        cfg.tuning.center,
        cfg.extra.streams.len()
    );
    message.push_str(&format!(
        "\nExtra recorders {}, extra decoders {}. Menu {:.0} px, {} and {}.",
        cfg.extra.recorders.len(),
        cfg.extra.decoders.len(),
        next.menu_width,
        if next.show_menu { "visible" } else { "hidden" },
        if next.lock_menu { "locked" } else { "unlocked" }
    ));
    if next.separate_panels {
        message.push_str("\nSeparate panel layout enabled.");
    }
    for note in &next.import_notes {
        message.push('\n');
        message.push_str(note);
    }
    if cfg.source.kind != Input::Demo {
        let h = &cfg.source.hardware;
        message.push_str(&format!(
            "\nUnverified receiver index {}, RX channel {}.",
            cfg.source.device, h.channel
        ));
        if !h.serial.is_empty() {
            message.push_str(&format!(" Serial {}", h.serial));
        }
    }
    for (i, v) in cfg.tuning.vfos.iter().enumerate().take(16) {
        message.push_str(&format!(
            "\n{}{}  {:?}  {} Hz, {} Hz bandwidth{}",
            v.label(i),
            if v.disabled { " (disabled)" } else { "" },
            v.mode,
            cfg.tuning.center.saturating_add_signed(i64::from(v.offset)),
            v.bandwidth,
            if v.mode == Mode::RAW && v.raw_rate_lock {
                " (follows monitor rate)"
            } else {
                ""
            }
        ));
    }
    if d > 16 {
        message.push_str(&format!("\n{} more channels", d - 16));
    }
    for v in &cfg.tuning.vfos {
        if !v.output.is_empty() {
            message.push_str(&format!("\nCheck audio output {}", v.output));
        }
    }
    message
}
#[test]
fn migration_preview_and_restart() {
    for scale in [1., 2., 3., 4.] {
        let config = serde_json::json!({"uiScale":scale,"fftRate":120,"fullWaterfallUpdate":false,"frequency":99900000});
        let p = convert(&config, &Value::Null, &Value::Null, &Value::Null).unwrap();
        let text = summary(&Preferences::default(), &p);
        assert!(text.contains("bookmarks") && text.contains("bias power"));
        let loaded: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(loaded.scale, scale as f32);
        assert_eq!(loaded.settings.fft_fps, 120);
        assert!(!loaded.full_waterfall_update);
    }
}

#[test]
fn independent_menu_states_and_import_capacity() {
    use serde_json::json;
    let mut config = json!({"frequency":99900000,"menuWidth":590,"showMenu":false,"lockMenuOrder":true,
        "moduleInstances":{"A":{"module":"radio"},"B":{"module":"radio"}},
        "menuElements":[{"name":"B","open":true},{"name":"A","open":false}]});
    for i in 0..33 {
        config["moduleInstances"][format!("Tape{i}")] = json!({"module":"recorder"});
    }
    let get = |value: &Value| convert(value, &Value::Null, &Value::Null, &Value::Null);
    let imported = get(&config).unwrap();
    assert_eq!(imported.settings.extra.recorders.len(), 32);
    assert!(imported.separate_panels && !imported.show_menu && imported.lock_menu);
    assert_eq!(imported.instance_order, ["radio1", "radio0"]);
    assert!(imported.instance_open["radio1"] && !imported.instance_open["radio0"]);
    assert_eq!(imported.menu_width, 590.);
    config["moduleInstances"]["Tape33"] = json!({"module":"recorder"});
    assert_eq!(get(&config).unwrap().settings.extra.recorders.len(), 33);
}

#[test]
fn importing_out_of_range_filters_reports_the_radio_and_width() {
    use serde_json::json;
    let config = json!({"moduleInstances":{"Voice":{"module":"radio"}}});
    let radio = json!({"Voice":{"selectedDemodId":1,"WFM":{"bandwidth":250001}}});
    let e = convert(&config, &radio, &Value::Null, &Value::Null)
        .err()
        .unwrap()
        .to_string();
    assert!(
        e.contains("Voice") && e.contains("250001") && e.contains("250000"),
        "{e}"
    );
}

#[test]
fn explicitly_inactive_profiles_never_create_an_active_receiver() {
    use serde_json::json;
    let read = |cfg: Value| convert(&cfg, &Value::Null, &Value::Null, &Value::Null).unwrap();
    assert!(!read(json!({"frequency":99900000})).settings.tuning.vfos[0].disabled);
    for modules in [
        json!({}),
        json!({"Tape":"recorder"}),
        json!({"Keep":{"module":"radio","enabled":false}}),
    ] {
        let p = read(json!({"moduleInstances":modules}));
        assert_eq!(p.settings.tuning.vfos.len(), 1);
        assert!(p.settings.tuning.vfos[0].disabled);
        assert!(summary(&Preferences::default(), &p).contains("(disabled)"));
        p.settings.validate_saved().unwrap();
    }
}

#[test]
fn disabled_radios_keep_identity_and_output_index() -> Result<()> {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("sdr-rs-mixed-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let cfg = json!({"moduleInstances":{"A":{"module":"radio","enabled":false},"B":"radio"},
        "vfoOffsets":{"A":12345,"B":45678},"streams":{"B":{"sink":"Audio"}}});
    fs::write(dir.join("config.json"), cfg.to_string())?;
    fs::write(
        dir.join("audio_sink_config.json"),
        json!({"B":{"device":"Desk"}}).to_string(),
    )?;
    let p = load(&dir)?;
    let v = &p.settings.tuning.vfos;
    assert_eq!(v.len(), 2);
    assert!(v[0].disabled && !v[1].disabled && p.separate_panels);
    assert_eq!((v[0].name.as_str(), v[0].offset), ("A", 12345));
    assert_eq!((v[1].name.as_str(), v[1].output.as_str()), ("B", "Desk"));
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn mixed_menu_and_omissions_appear_in_preview() {
    use serde_json::json;
    let c = json!({"moduleInstances":{"RX":"radio","East":"meteor_demodulator","West":"dab_decoder","One":"recorder","Offline":{"module":"scanner","enabled":false},"My Tool":"some_external"},
    "menuElements":[{"name":"Source"},{"name":"RX"},{"name":"Scanner"},{"name":"One"},{"name":"West","open":false},{"name":"Display"}]});
    let p = convert(&c, &Value::Null, &Value::Null, &Value::Null).unwrap();
    assert_eq!(
        p.instance_order,
        [
            "panel0",
            "radio0",
            "panel3",
            "recorder0",
            "decoder1",
            "panel5"
        ]
    );
    assert_eq!(p.settings.extra.decoders[0].name, "West");
    assert!(!p.instance_open["decoder1"]);
    let text = summary(&Preferences::default(), &p);
    assert!(
        text.contains("Skipped Offline")
            && text.contains("My Tool (some_external) imported as a disabled")
            && text.contains("East (meteor_demodulator)")
    );
    let mut opts = crate::options::Options::default();
    p.instances.apply(&mut opts);
    assert!(opts.sdrpp_plugins.is_empty());
    assert!(serde_json::to_string(&p).unwrap().contains("My Tool"));
}

#[test]
fn disabled_decoders_survive_an_import_and_dont_start() -> Result<()> {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("sdr-rs-inactive-decoders-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let cfg = json!({"moduleInstances":{"A":{"module":"meteor_demodulator","enabled":false},"B":"pager_decoder","C":{"module":"dab_decoder","enabled":false}},
        "vfoOffsets":{"A":4500,"B":-200,"C":1000},"menuElements":[{"name":"C","open":true},{"name":"B","open":false}]});
    fs::write(dir.join("config.json"), cfg.to_string())?;
    fs::write(
        dir.join("meteor_demodulator_config.json"),
        json!({"A":{"oqpsk":true}}).to_string(),
    )?;
    let p = load(&dir)?;
    let s = &p.settings;
    assert!(
        s.extra.decoder_disabled
            && s.extra.oqpsk
            && s.extra.decoders[0].enabled
            && !s.extra.decoders[1].enabled
    );
    assert_eq!(s.extra.decoders[0].name, "B");
    assert_eq!(s.tuning.vfos[s.extra.decoder_vfo - 1].offset, 4500);
    assert!(s.tuning.vfos[s.extra.decoder_vfo - 1].disabled);
    assert!(crate::decoder::Decoder::new(&s.extra, 48000, &s.tuning)?.is_none());
    assert!(p.instance_open["decoder2"] && !p.instance_open["decoder1"]);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn migration_preserves_manual_rig_targets_and_scan_plan() -> Result<()> {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("sdr-rs-rig-profile-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let put = |file: &str, v: Value| fs::write(dir.join(file), v.to_string());
    put(
        "config.json",
        json!({"frequency":99900000,"moduleInstances":{"Rx":"radio","Scan":"scanner","Link":"rigctl_client","Local":"rigctl_server","Tape":"recorder","Tape2":"recorder"}}),
    )?;
    put(
        "scanner_config.json",
        json!({"Scan":{"startFreq":100000,"stopFreq":200000,"interval":2000,"level":-90,"tuningTime":250}}),
    )?;
    put(
        "rigctl_server_config.json",
        json!({"Local":{"host":"localhost","port":4542,"recording":true,"autoStart":true,"tuning":false,"vfo":"Rx","recorder":"Tape2"}}),
    )?;
    put(
        "rigctl_client_config.json",
        json!({"Link":{"host":"127.0.0.1","port":4532,"ifFreq":10700000}}),
    )?;
    let p = load(&dir)?;
    let x = &p.settings.extra;
    assert_eq!((p.scan_range.step, p.scan_range.threshold), (2000, -90.));
    assert_eq!((x.rig_vfo, x.rig_recorder, x.rig_if), (1, 1, 10700000));
    assert!(
        x.rig_lock_frequency
            && x.rig_server_manual
            && x.rig_client_manual
            && x.rig_record_dir.is_empty()
    );
    assert_eq!(p.settings.rigctl, "localhost:4542");
    put("scanner_config.json", json!({"Scan":{"interval":0}}))?;
    assert!(load(&dir).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
