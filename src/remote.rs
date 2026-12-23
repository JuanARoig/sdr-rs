//! SDR++ SmGui wire elements. Bound layout complexity before rendering.
use crate::source::{Direct, GAIN_STEPS, Input, SourceConfig, gain_index};
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Float(f32),
    Text(String),
}
use Value::*;
fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    data.split_off(..n).context("Truncated SDR++ UI")
}
impl Value {
    fn read(data: &mut &[u8]) -> Result<Self> {
        Ok(match take(data, 1)?[0] {
            1 => Bool(take(data, 1)?[0] != 0),
            2 => Int(i32::from_le_bytes(take(data, 4)?.try_into()?)),
            3 => {
                let f = f32::from_le_bytes(take(data, 4)?.try_into()?);
                ensure!(f.is_finite(), "Invalid control value");
                Float(f)
            }
            4 => {
                let n = u16::from_le_bytes(take(data, 2)?.try_into()?);
                Text(String::from_utf8_lossy(take(data, n as usize)?).into_owned())
            }
            _ => bail!("Unknown SDR++ UI value"),
        })
    }
    fn write(&self, out: &mut Vec<u8>) -> Result<()> {
        match self {
            Bool(v) => out.extend([1, *v as u8]),
            Int(v) => {
                out.push(2);
                out.extend(v.to_le_bytes());
            }
            Float(v) => {
                out.push(3);
                out.extend(v.to_le_bytes());
            }
            Text(v) => {
                out.push(4);
                out.extend(u16::try_from(v.len())?.to_le_bytes());
                out.extend(v.as_bytes());
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Action(pub String, pub Value);
impl Action {
    pub fn encode(self) -> Result<Vec<u8>> {
        let mut out = vec![1]; // request a fresh menu, including dependent controls
        Text(self.0).write(&mut out)?;
        self.1.write(&mut out)?;
        ensure!(out.len() <= MAX_ACTION, "SDR++ action is too long");
        Ok(out)
    }
    pub fn parse(mut data: &[u8]) -> Result<(bool, Self)> {
        let sync = take(&mut data, 1)?[0] != 0;
        let Text(label) = Value::read(&mut data)? else {
            bail!("Invalid control label")
        };
        let v = Value::read(&mut data)?;
        ensure!(data.is_empty(), "Trailing action data");
        Ok((sync, Action(label, v)))
    }
}
#[derive(Debug)]
pub struct Widget {
    pub code: u8,
    pub disabled: bool,
    pub args: Vec<Value>,
}
const MAX_ACTION: usize = 65524;
const LAYOUT_DEPTH: usize = 12;
pub const MAX_CONTROLS: usize = 1024;
pub fn parse(mut data: &[u8]) -> Result<Vec<Widget>> {
    ensure!(data.len() <= 1024 * 1024, "Oversize remote menu");
    let mut widgets = vec![];
    let mut depth = 0usize;
    let mut blocks = Vec::new();
    while !data.is_empty() {
        let header = take(&mut data, 3)?;
        ensure!(header[0] == 0, "Expected draw step");
        let code = header[1];
        let count = match code {
            2 => {
                depth += 1;
                continue;
            }
            3 => {
                depth = depth.checked_sub(1).context("Invalid disabled block")?;
                continue;
            }
            0 | 1 | 0x83 | 0x85 | 0x86 | 0x92 | 0x94 => 0,
            0x87 | 0x8e | 0x96 | 0x97 => 1,
            0x84 | 0x8b | 0x90 | 0x91 | 0x95 => 2,
            0x81 | 0x82 => 3,
            0x80 | 0x8d => 4,
            0x8a | 0x8f => 5,
            0x88 | 0x89 | 0x8c | 0x93 => 6,
            _ => bail!("Unknown SDR++ draw step {code}"),
        };
        let args = (0..count)
            .map(|_| Value::read(&mut data))
            .collect::<Result<Vec<_>>>()?;
        match (code, args.as_slice()) {
            (0x82, [Int(1..=32), Text(_), Bool(_)])
            | (0x93, [Text(_), Int(1..=32), Int(_), Float(_), Float(_), Float(_)])
            | (0x90 | 0x91, [Text(_), Int(_)])
            | (0x96, [Int(0..=31)])
            | (0x95, [Int(_), Float(_)])
            | (0x97, [Float(_)]) => (),
            (0x82 | 0x90 | 0x91 | 0x93 | 0x95..=0x97, _) => bail!("Invalid remote layout"),
            _ => (),
        }
        match code {
            0x85 | 0x91 | 0x93 => {
                ensure!(blocks.len() < LAYOUT_DEPTH, "Remote layout too deep");
                blocks.push(code + 1);
            }
            0x86 | 0x92 | 0x94 => ensure!(blocks.pop() == Some(code), "Unbalanced remote layout"),
            _ => (),
        }
        ensure!(widgets.len() < MAX_CONTROLS, "Too many remote controls");
        let bias =
            matches!(args.first(),Some(Text(id)) if id.to_ascii_lowercase().contains("bias"));
        widgets.push(Widget {
            code,
            disabled: depth != 0 || bias,
            args,
        });
    }
    ensure!(blocks.is_empty(), "Unclosed remote layout");
    ensure!(depth == 0, "Unclosed disabled block");
    Ok(widgets)
}

pub const SOURCE_LABEL: &str = "Receiver source";
#[derive(Clone, Debug, Default)]
pub struct DeviceMenu {
    pub rates: Vec<u32>,
    pub antennas: Vec<String>,
    pub clocks: Vec<String>,
    pub widths: Vec<u32>,
    pub stages: Vec<(String, i32, i32, i32, i32)>,
}
impl DeviceMenu {
    pub(crate) fn values(dst: &mut Vec<u32>, min: f64, max: f64, step: f64, current: u32) {
        if !min.is_finite() || !max.is_finite() || min > max || max < 1. || !step.is_finite() {
            return;
        }
        let valid = |v: f64| {
            v >= min
                && v <= max
                && (step <= 0. || ((v - min) / step - ((v - min) / step).round()).abs() < 1e-6)
        };
        for v in [min.ceil(), max.floor(), current as f64].into_iter().chain(
            RATES
                .into_iter()
                .chain(LIME_RATES)
                .chain(LIME_BW)
                .map(f64::from),
        ) {
            if valid(v) && v > 0. && v <= u32::MAX as f64 {
                dst.push(v as u32);
            }
        }
        if step >= 1. && (max - min) / step < 128. {
            for i in 0..=((max - min) / step) as u32 {
                let v = min + f64::from(i) * step;
                if v >= 1. && v.fract() == 0. {
                    dst.push(v as u32);
                }
            }
        }
        dst.sort_unstable();
        dst.dedup();
        dst.truncate(256);
    }
    pub fn read(c: &SourceConfig) -> Result<Self> {
        if c.kind == Input::Native {
            let rates = match c.address.as_str() {
                "sdrplay" if c.hardware.low_if().is_none() => {
                    (2..=10).map(|v| v * 1_000_000).collect()
                }
                "rtlsdr" => vec![
                    250000, 1024000, 1536000, 1792000, 1920000, 2048000, 2160000, 2400000, 2560000,
                    2880000, 3200000,
                ],
                "kcsdr" => (1..=8).map(|v| v * 5_000_000).collect(),
                "sddc" => vec![4_000_000, 8_000_000, 16_000_000, 32_000_000, 64_000_000],
                "hermes" => vec![48000, 96000, 192000, 384000],
                "rfspace" => {
                    // Cloud IQ/SDR use a different reference clock from NetSDR and SDR-IP.
                    let cloud = [1228800, 614400, 307200, 153600, 76800, 38400];
                    let net = [800000, 400000, 200000, 100000, 50000];
                    if net.contains(&c.rate) {
                        net.to_vec()
                    } else {
                        cloud.to_vec()
                    }
                }
                "fobossdr" | "perseus" => crate::native::receivers::sample_rates(c)?,
                _ => Vec::new(),
            };
            if !rates.is_empty() {
                return Ok(Self {
                    rates,
                    ..Default::default()
                });
            }
        }
        if c.kind == Input::Native && c.address == "bladerf" {
            return crate::native::synchronous::blade_menu(c);
        }
        if c.kind == Input::Native && c.address == "hackrf" {
            return Ok(Self {
                rates: vec![
                    2_000_000, 4_000_000, 5_000_000, 8_000_000, 10_000_000, 16_000_000, 20_000_000,
                ],
                widths: vec![
                    1750000, 2500000, 3500000, 5000000, 5500000, 6000000, 7000000, 8000000,
                    9000000, 10000000, 12000000, 14000000, 15000000, 20000000, 24000000, 28000000,
                ],
                ..Default::default()
            });
        }
        if c.kind == Input::Native && matches!(c.address.as_str(), "plutosdr" | "pluto-ip") {
            return Ok(Self {
                rates: (2..=122).map(|i| i * 500_000).chain([61_440_000]).collect(),
                widths: (2..=104).map(|i| i * 500_000).collect(),
                ..Default::default()
            });
        }
        #[cfg(not(target_os = "android"))]
        if c.kind == Input::Native
            && matches!(c.address.as_str(), "airspy" | "airspyhf" | "hydrasdr")
        {
            return Ok(Self {
                rates: crate::native::discover::air_rates(c)?,
                ..Default::default()
            });
        }
        if c.kind == Input::Native && c.address == "usrp" && c.hardware.uhd_slot.is_empty() {
            return crate::native::discover::usrp_menu(c);
        }
        #[cfg(any(feature = "soapy", not(any(target_os = "android", target_os = "ios"))))]
        if c.kind == Input::Soapy {
            let caps = crate::source::soapy::inspect(&c.address, c.hardware.channel as usize)?;
            let mut m = Self {
                antennas: caps.antennas.into_iter().take(128).collect(),
                ..Default::default()
            };
            for r in caps.rates {
                Self::values(&mut m.rates, r.minimum, r.maximum, r.step, c.rate);
            }
            m.rates.retain(|r| crate::source::validate_rate(*r).is_ok());
            for r in caps.bandwidths {
                Self::values(
                    &mut m.widths,
                    r.minimum,
                    r.maximum,
                    r.step,
                    c.hardware.rf_filter.unwrap_or(c.rate),
                );
            }
            for (name, r, v) in caps.gains.into_iter().take(32) {
                if r.minimum.is_finite()
                    && r.maximum.is_finite()
                    && r.maximum >= r.minimum
                    && (r.minimum * 10.).ceil() <= (r.maximum * 10.).floor()
                    && r.minimum >= -1000.
                    && r.maximum <= 1000.
                {
                    m.stages.push((
                        name,
                        (r.minimum * 10.).ceil() as i32,
                        (r.maximum * 10.).floor() as i32,
                        ((r.step * 10.).round() as i32).max(1),
                        (v * 10.).round() as i32,
                    ));
                }
            }
            return Ok(m);
        }
        Ok(Self::default())
    }
}
#[derive(Default)]
pub struct Server {
    pub device: DeviceMenu,
    pub rsp_model: Option<u8>,
    pub choices: Vec<SourceConfig>,
    pub selected: usize,
    pub running: bool,
    pub swap: bool,
    pub dc_block: bool,
}
const GAIN: &str = "Gain step##gain";
const AGC: &str = "Tuner AGC";
const DIRECT: &str = "Direct sampling";
const DIGITAL: &str = "Digital AGC";
const OFFSET: &str = "Offset tuning";
const PPM: &str = "PPM correction";
const SWAP: &str = "Swap I/Q";
const DC: &str = "DC removal";
pub const RATE_LABEL: &str = "Sample rate";
pub const RATES: [u32; 10] = [
    1024000, 1200000, 1536000, 1792000, 1920000, 2048000, 2160000, 2400000, 2560000, 2880000,
];
const LIME_RATES: [u32; 9] = [
    1_000_000, 2_000_000, 2_500_000, 4_000_000, 5_000_000, 8_000_000, 10_000_000, 20_000_000,
    30_720_000,
];
const LIME_BW: [u32; 8] = [
    0, 1_400_000, 2_000_000, 3_000_000, 5_000_000, 10_000_000, 20_000_000, 30_000_000,
];
fn lime(c: &SourceConfig) -> bool {
    c.kind == Input::Native && c.address == "limesdr"
}
impl Server {
    fn rates(&self, c: &SourceConfig) -> &[u32] {
        if lime(c) {
            &LIME_RATES
        } else if matches!(c.kind, Input::Soapy | Input::Native) {
            &self.device.rates
        } else {
            &RATES
        }
    }
}
#[test]
fn lime_server_only_reconfigures_paths_before_start() -> Result<()> {
    let mut server = Server::default();
    let mut c = SourceConfig {
        kind: Input::Native,
        address: "limesdr".into(),
        ..Default::default()
    };
    let menu = parse(&server.menu(&c, c.rate)?)?;
    assert!(menu.len() >= 7);
    for (key, id) in [
        (RATE_LABEL, 2),
        ("RX channel", 1),
        ("Antenna", 3),
        ("RF bandwidth", 4),
    ] {
        server.apply(&mut c, Action(key.into(), Int(id)))?;
        assert!(server.apply(&mut c, Action(key.into(), Int(99))).is_err());
        server.running = true;
        assert!(server.apply(&mut c, Action(key.into(), Int(0))).is_err());
        server.running = false;
    }
    assert_eq!(
        (
            c.rate,
            c.hardware.channel,
            c.hardware.antenna,
            c.hardware.rf_filter
        ),
        (2500000, 1, Some(2), Some(5000000))
    );
    assert!(!c.bias_tee);
    Ok(())
}
pub(crate) fn chosen_rate(rates: &[u32], index: i32, running: bool) -> Option<u32> {
    if running {
        return None;
    }
    let rate = *rates.get(usize::try_from(index).ok()?)?;
    crate::source::validate_rate(rate).ok()?;
    Some(rate)
}
pub fn selectable_rate(c: &SourceConfig) -> bool {
    lime(c)
        || (c.kind == Input::Native
            && (matches!(
                c.address.as_str(),
                "usrp"
                    | "bladerf"
                    | "hackrf"
                    | "plutosdr"
                    | "pluto-ip"
                    | "kcsdr"
                    | "rtlsdr"
                    | "sddc"
                    | "rfspace"
                    | "fobossdr"
                    | "perseus"
                    | "hermes"
            ) || (c.address == "sdrplay" && c.hardware.low_if().is_none())
                || (!cfg!(target_os = "android")
                    && matches!(c.address.as_str(), "airspy" | "airspyhf" | "hydrasdr"))))
        || matches!(
            c.kind,
            Input::Soapy | Input::Rtl | Input::RtlTcp | Input::Demo
        )
}
impl Server {
    pub fn menu(&self, c: &SourceConfig, rate: u32) -> Result<Vec<u8>> {
        let mut buf = vec![];
        let mut step = |code: u8, args: &[Value]| -> Result<()> {
            buf.extend([0, code, 1]);
            for v in args {
                v.write(&mut buf)?;
            }
            Ok(())
        };
        step(0x8e, &[Text(format!("sdr-rs · {:?} · {rate} S/s", c.kind))])?;
        step(0x8b, &[Text(SWAP.into()), Bool(self.swap)])?;
        step(0x8b, &[Text(DC.into()), Bool(self.dc_block)])?;
        if !self.running && self.choices.len() > 1 {
            let options = self
                .choices
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{} · {:?} · {} S/s\0", i + 1, c.kind, c.rate))
                .collect::<String>();
            step(
                0x80,
                &[
                    Text(SOURCE_LABEL.into()),
                    Int(self.selected as i32),
                    Text(options),
                    Int(-1),
                ],
            )?;
        }
        if !self.running && selectable_rate(c) && !self.rates(c).is_empty() {
            let mut options = self
                .rates(c)
                .iter()
                .map(|r| format!("{r} S/s\0"))
                .collect::<String>();
            let index = self
                .rates(c)
                .iter()
                .position(|&r| r == rate)
                .unwrap_or_else(|| {
                    options.push_str(&format!("{rate} S/s\0"));
                    self.rates(c).len()
                });
            step(
                0x80,
                &[
                    Text(RATE_LABEL.into()),
                    Int(index as i32),
                    Text(options),
                    Int(-1),
                ],
            )?;
        }
        let h = &c.hardware;
        let widths: Vec<String> = self
            .device
            .widths
            .iter()
            .map(|v| format!("{v} Hz"))
            .collect();
        for (id, choices, index) in [
            (
                "RX antenna",
                &self.device.antennas,
                self.device.antennas.iter().position(|v| v == &h.rx_antenna),
            ),
            (
                "Clock reference",
                &self.device.clocks,
                self.device.clocks.iter().position(|v| v == &h.uhd_clock),
            ),
            (
                "RX bandwidth",
                &widths,
                self.device
                    .widths
                    .iter()
                    .position(|v| Some(*v) == h.rf_filter),
            ),
        ] {
            if !choices.is_empty() {
                let mut names = choices.iter().map(|v| format!("{v}\0")).collect::<String>();
                if index.is_none() {
                    names.push_str("Current\0");
                }
                step(
                    0x80,
                    &[
                        Text(id.into()),
                        Int(index.unwrap_or(choices.len()) as i32),
                        Text(names),
                        Int(-1),
                    ],
                )?;
            }
        }
        if c.kind == Input::Soapy {
            step(
                0x8b,
                &[
                    Text(AGC.into()),
                    Bool(c.gain.is_none() && h.stages.is_empty()),
                ],
            )?;
            for (name, lo, hi, _, init) in &self.device.stages {
                let db = h
                    .stages
                    .iter()
                    .find(|(n, _)| n == name)
                    .map_or(*init, |(_, v)| (v * 10.).round() as i32);
                step(
                    0x88,
                    &[
                        Text(format!("{name} (0.1 dB)")),
                        Int(db.clamp(*lo, *hi)),
                        Int(*lo),
                        Int(*hi),
                        Int(1),
                        Int(0),
                    ],
                )?;
            }
        }
        if c.kind == Input::Native {
            step(0x8e, &[Text(c.address.clone())])?;
            if !self.running && lime(c) {
                let h = &c.hardware;
                let mut bandwidths = LIME_BW
                    .iter()
                    .map(|hz| {
                        if *hz == 0 {
                            "Default\0".into()
                        } else {
                            format!("{hz} Hz\0")
                        }
                    })
                    .collect::<String>();
                let bw = LIME_BW
                    .iter()
                    .position(|&n| Some(n) == h.rf_filter)
                    .unwrap_or_else(|| {
                        if let Some(rate) = h.rf_filter {
                            bandwidths.push_str(&format!("{rate} Hz\0"));
                            LIME_BW.len()
                        } else {
                            0
                        }
                    });
                for (label, index, options) in [
                    (
                        "RX channel",
                        i32::from(h.channel.min(1)),
                        "RX0\0RX1\0".into(),
                    ),
                    (
                        "Antenna",
                        h.antenna.map_or(0, |n| i32::from(n.min(3)) + 1),
                        "Default\0NONE\0LNAH\0LNAL\0LNAW\0".into(),
                    ),
                    ("RF bandwidth", bw as i32, bandwidths),
                ] {
                    step(
                        0x80,
                        &[Text(label.into()), Int(index), Text(options), Int(-1)],
                    )?;
                }
            }
            for k in crate::native::panel::controls(c, self.rsp_model) {
                if !self.device.widths.is_empty() && k.name == "Live bandwidth (Hz)" {
                    continue;
                }
                if k.toggle {
                    step(0x8b, &[Text(k.name.into()), Bool(k.value != 0)])?;
                } else if k.step > 1 {
                    // SmGui's SliderInt takes a format ID, not a step. Send discrete
                    // gains as choices so clients can only select supported values.
                    let labels = (k.min..=k.max)
                        .step_by(k.step as usize)
                        .map(|v| format!("{v}\0"))
                        .collect::<String>();
                    step(
                        0x80,
                        &[
                            Text(k.name.into()),
                            Int((k.value - k.min) / k.step),
                            Text(labels),
                            Int(-1),
                        ],
                    )?;
                } else {
                    step(
                        0x88,
                        &[
                            Text(k.name.into()),
                            Int(k.value),
                            Int(k.min),
                            Int(k.max),
                            Int(1),
                            Int(0),
                        ],
                    )?;
                }
            }
        }
        if matches!(c.kind, Input::Rtl | Input::RtlTcp) {
            step(0x8b, &[Text(AGC.into()), Bool(c.gain.is_none())])?;
            if let Some(db) = c.gain {
                let i = gain_index(db);
                step(
                    0x88,
                    &[
                        Text(GAIN.into()),
                        Int(i as i32),
                        Int(0),
                        Int(GAIN_STEPS.len() as i32 - 1),
                        Int(1),
                        Int(0),
                    ],
                )?;
                step(0x8e, &[Text(format!("{db:.1} dB"))])?;
            }
            step(
                0x8a,
                &[Text(PPM.into()), Int(c.ppm), Int(1), Int(10), Int(0)],
            )?;
            step(
                0x80,
                &[
                    Text(DIRECT.into()),
                    Int(c.direct as i32),
                    Text("Off\0I\0Q\0".into()),
                    Int(-1),
                ],
            )?;
            step(0x8b, &[Text(OFFSET.into()), Bool(c.offset_tuning)])?;
            step(0x8b, &[Text(DIGITAL.into()), Bool(c.digital_agc)])?;
        }
        Ok(buf)
    }
    /// Returns true only when the requested hardware configuration changed.
    pub fn apply(&mut self, c: &mut SourceConfig, Action(id, value): Action) -> Result<bool> {
        match (id.as_str(), value) {
            (SOURCE_LABEL, Int(i)) if !self.running => {
                let index = usize::try_from(i)?;
                *c = self
                    .choices
                    .get(index)
                    .context("Invalid source index")?
                    .clone();
                self.selected = index;
                return Ok(false);
            }
            (SWAP, Bool(b)) => {
                self.swap = b;
                return Ok(false);
            }
            (DC, Bool(b)) => {
                self.dc_block = b;
                return Ok(false);
            }
            (RATE_LABEL, Int(i)) if selectable_rate(c) => {
                c.rate = chosen_rate(self.rates(c), i, self.running)
                    .context("Invalid sample rate selection or receiver running")?;
                return Ok(false);
            }
            ("RX channel", Int(n @ 0..=1)) if lime(c) && !self.running => {
                c.hardware.channel = n as u8;
                return Ok(false);
            }
            ("Antenna", Int(n @ 0..=4)) if lime(c) && !self.running => {
                c.hardware.antenna = (n as u8).checked_sub(1);
                return Ok(false);
            }
            ("RF bandwidth", Int(n)) if lime(c) && !self.running => {
                let bandwidth = *LIME_BW
                    .get(usize::try_from(n)?)
                    .context("Invalid Lime bandwidth")?;
                c.hardware.rf_filter = (bandwidth > 0).then_some(bandwidth);
                c.hardware.filter_preset = None;
                return Ok(false);
            }
            ("RX antenna", Int(n)) => {
                c.hardware.rx_antenna = self
                    .device
                    .antennas
                    .get(usize::try_from(n)?)
                    .context("Invalid antenna")?
                    .clone()
            }
            ("Clock reference", Int(n)) => {
                c.hardware.uhd_clock = self
                    .device
                    .clocks
                    .get(usize::try_from(n)?)
                    .context("Invalid clock")?
                    .clone()
            }
            ("RX bandwidth", Int(n)) => {
                c.hardware.rf_filter = Some(
                    *self
                        .device
                        .widths
                        .get(usize::try_from(n)?)
                        .context("Invalid bandwidth")?,
                )
            }
            (AGC, Bool(enabled)) if c.kind == Input::Soapy => {
                c.gain = (!enabled).then_some(0.);
                c.hardware.stages.clear();
            }
            (label, Int(n)) if c.kind == Input::Soapy => {
                let (key, lo, hi, step, _) = self
                    .device
                    .stages
                    .iter()
                    .find(|(name, ..)| label == format!("{name} (0.1 dB)"))
                    .context("Unknown gain")?;
                ensure!((*lo..=*hi).contains(&n), "Invalid gain");
                let n = lo + ((n - lo) / step) * step;
                c.hardware.stages.retain(|(k, _)| k != key);
                c.hardware.stages.push((key.clone(), n as f64 / 10.));
            }
            (label, v) if c.kind == Input::Native => {
                ensure!(
                    self.device.widths.is_empty() || label != "Live bandwidth (Hz)",
                    "Use RX bandwidth"
                );
                let k = crate::native::panel::controls(c, self.rsp_model)
                    .into_iter()
                    .find(|k| k.name == label)
                    .context("Unknown receiver control")?;
                let n = match (k.toggle, v) {
                    (true, Bool(v)) => i32::from(v),
                    (false, Int(i)) if k.step > 1 => {
                        ensure!(
                            (0..=(k.max - k.min) / k.step).contains(&i),
                            "Invalid receiver control selection"
                        );
                        k.min + i * k.step
                    }
                    (false, Int(n)) => n,
                    _ => bail!("Invalid receiver control type"),
                };
                ensure!(k.set(c, n), "Invalid receiver control value");
                return Ok(true);
            }
            _ if !matches!(c.kind, Input::Rtl | Input::RtlTcp) => bail!("No RTL controls"),
            (AGC, Bool(auto)) => c.gain = (!auto).then_some(21.),
            (GAIN, Int(index)) if c.gain.is_some() => {
                c.gain = Some(
                    *GAIN_STEPS
                        .get(usize::try_from(index)?)
                        .context("Invalid gain step")? as f32
                        / 10.,
                )
            }
            (PPM, Int(ppm @ -488..=488)) => c.ppm = ppm,
            (DIRECT, Int(n @ 0..=2)) => c.direct = [Direct::Off, Direct::I, Direct::Q][n as usize],
            (DIGITAL, Bool(v)) => c.digital_agc = v,
            (OFFSET, Bool(v)) => c.offset_tuning = v,
            _ => bail!("Invalid remote action"),
        }
        Ok(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn action_roundtrip_and_gain_limits() -> Result<()> {
        let mut s = Server::default();
        let mut cfg = SourceConfig {
            kind: Input::Rtl,
            ..Default::default()
        };
        let a = Action(AGC.into(), Bool(false));
        let bytes = a.clone().encode()?;
        for i in 0..bytes.len() {
            assert!(Action::parse(&bytes[..i]).is_err());
        }
        assert_eq!(Action::parse(&bytes)?, (true, a.clone()));
        assert!(s.apply(&mut cfg, a)?);
        assert!(s.apply(&mut cfg, Action(GAIN.into(), Int(31))).is_err());
        assert!(s.apply(&mut cfg, Action(GAIN.into(), Int(30)))?);
        assert_eq!(cfg.gain, Some(52.5));
        assert!(
            s.apply(&mut cfg, Action("Bias T".into(), Bool(true)))
                .is_err()
        );
        let menu = s.menu(&cfg, 1024000)?;
        assert!(parse(&menu)?.iter().any(|w| w.code == 0x88));
        assert!(parse(&menu[..menu.len() - 1]).is_err());
        assert!(parse(&[0, 0x8e, 0, 4, 5, 0, 1]).is_err());
        Ok(())
    }
}

#[test]
fn native_controls_validate_wire_values_while_running() -> Result<()> {
    let mut c = SourceConfig {
        kind: Input::Native,
        address: "hackrf".into(),
        ..Default::default()
    };
    let mut s = Server {
        running: true,
        ..Default::default()
    };
    for (id, value) in [
        ("LNA", Int(9)),
        ("VGA", Int(64)),
        ("Amplifier", Int(1)),
        ("Bias tee", Bool(true)),
        ("LNA", Int(i32::MIN)),
        (SOURCE_LABEL, Int(0)),
    ] {
        assert!(s.apply(&mut c, Action(id.into(), value)).is_err());
    }
    let widgets = parse(&s.menu(&c, c.rate)?)?;
    assert!(widgets.iter().any(|w| w.code == 0x80
        && w.args
            == [
                Text("LNA".into()),
                Int(2),
                Text("0\x008\x0016\x0024\x0032\x0040\x00".into()),
                Int(-1)
            ]));
    assert_eq!(c.hardware.lna, None);
    assert!(s.apply(&mut c, Action("LNA".into(), Int(4)))?);
    assert_eq!(c.hardware.lna, Some(32));
    assert!(s.apply(&mut c, Action("Amplifier".into(), Bool(true)))?);
    assert!(c.hardware.amp);
    Ok(())
}

#[test]
fn smgui_preserves_nested_controls_and_rejects_bad_layouts() {
    fn step(c: u8, a: &[Value]) -> Vec<u8> {
        let mut b = vec![0, c, 0];
        for x in a {
            x.write(&mut b).unwrap();
        }
        b
    }
    let popup = step(0x91, &[Text("AGC".into()), Int(0)]);
    let menu = [
        step(0x90, &[Text("AGC".into()), Int(0)]),
        popup.clone(),
        step(
            0x93,
            &[
                Text("Settings".into()),
                Int(2),
                Int(0),
                Float(0.),
                Float(0.),
                Float(0.),
            ],
        ),
        step(0x95, &[Int(0), Float(0.)]),
        step(0x96, &[Int(1)]),
        step(0x8b, &[Text("Bias".into()), Bool(true)]),
        step(0x94, &[]),
        step(0x92, &[]),
    ]
    .concat();
    let w = parse(&menu).unwrap();
    assert_eq!(w.len(), 8);
    assert!(w[5].disabled);
    assert!(parse(&menu[..menu.len() - 3]).is_err());
    assert!(parse(&step(0x82, &[Int(i32::MAX), Text("".into()), Bool(false)])).is_err());
    assert!(parse(&popup.repeat(13)).is_err());
    assert!(parse(&step(0x94, &[])).is_err());
}

#[test]
fn remote_capabilities_validate_indices_and_preserve_local_settings() -> Result<()> {
    let mut c = SourceConfig {
        kind: Input::Soapy,
        bias_tee: true,
        ..Default::default()
    };
    let mut s = Server::default();
    s.device.antennas = vec!["RX A".into(), "RX B".into()];
    DeviceMenu::values(&mut s.device.rates, 1e6, 2e6, 250000., 0);
    assert_eq!(
        s.device.rates,
        [1000000, 1250000, 1500000, 1750000, 2000000]
    );
    s.device.stages.push(("LNA".into(), -10, 50, 5, 0));
    s.device.widths = vec![500000];
    assert!(!s.apply(&mut c, Action(RATE_LABEL.into(), Int(2)))?);
    s.running = true;
    assert!(s.apply(&mut c, Action(RATE_LABEL.into(), Int(0))).is_err());
    assert!(s.apply(&mut c, Action("RX antenna".into(), Int(1)))?);
    assert!(
        s.apply(&mut c, Action("RX antenna".into(), Int(-1)))
            .is_err()
    );
    assert_eq!(c.hardware.rx_antenna, "RX B");
    assert!(s.apply(&mut c, Action("RX bandwidth".into(), Int(0)))?);
    assert!(s.apply(&mut c, Action("LNA (0.1 dB)".into(), Int(24)))?);
    assert_eq!(c.hardware.stages[0].1, 2.);
    assert!(s.apply(&mut c, Action(AGC.into(), Bool(true)))?);
    assert!(c.hardware.stages.is_empty() && c.bias_tee);
    parse(&s.menu(&c, c.rate)?)?;
    Ok(())
}

#[test]
fn stopped_native_menus_offer_and_enforce_device_rates() -> Result<()> {
    for id in ["plutosdr", "hackrf", "airspy", "airspyhf", "hydrasdr"] {
        let mut cfg = SourceConfig {
            kind: Input::Native,
            address: id.into(),
            ..Default::default()
        };
        let device = if matches!(id, "plutosdr" | "hackrf") {
            DeviceMenu::read(&cfg)?
        } else {
            DeviceMenu {
                rates: vec![768000, 2500000],
                ..Default::default()
            }
        };
        let mut server = Server {
            device,
            ..Default::default()
        };
        if id == "plutosdr" {
            assert_eq!(server.device.rates.last(), Some(&61_440_000));
            assert_eq!(server.device.widths.last(), Some(&52_000_000));
            assert!(crate::source::validate_rate(64_000_001).is_err());
        }
        let rate = server.device.rates[1];
        let offered = |s: &Server, c: &SourceConfig| -> Result<bool> {
            Ok(parse(&s.menu(c, c.rate)?)?
                .iter()
                .any(|w| w.args.first() == Some(&Text(RATE_LABEL.into()))))
        };
        assert!(offered(&server, &cfg)?);
        let action = |i| Action(RATE_LABEL.into(), Int(i));
        assert!(!server.apply(&mut cfg, action(1))?);
        assert_eq!(cfg.rate, rate);
        assert!(server.apply(&mut cfg, action(-1)).is_err());
        assert!(server.apply(&mut cfg, action(999)).is_err());
        server.running = true;
        assert!(!offered(&server, &cfg)?);
        assert!(server.apply(&mut cfg, action(0)).is_err());
        assert_eq!(cfg.rate, rate);
    }
    Ok(())
}

#[test]
fn extended_receiver_rate_menus() -> Result<()> {
    for (driver, high) in [
        ("sdrplay", 10000000),
        ("perseus", 2000000),
        ("fobossdr", 50000000),
        ("rfspace", 1228800),
        ("kcsdr", 40000000),
        ("rtlsdr", 3200000),
        ("sddc", 64000000),
        ("hermes", 384000),
    ] {
        let mut c = SourceConfig {
            kind: Input::Native,
            address: driver.into(),
            ..Default::default()
        };
        let device = if matches!(driver, "perseus" | "fobossdr") {
            DeviceMenu {
                rates: vec![500000, high],
                ..Default::default()
            }
        } else {
            DeviceMenu::read(&c)?
        };
        let mut s = Server {
            device,
            ..Default::default()
        };
        let idx = s.device.rates.iter().position(|&v| v == high).unwrap();
        let shown = |s: &Server, c: &SourceConfig| -> Result<bool> {
            Ok(parse(&s.menu(c, c.rate)?)?
                .iter()
                .any(|w| w.args.first() == Some(&Text(RATE_LABEL.into()))))
        };
        assert!(shown(&s, &c)?, "{driver}");
        let select = || Action(RATE_LABEL.into(), Int(idx as i32));
        s.apply(&mut c, select())?;
        assert_eq!(c.rate, high);
        s.running = true;
        assert!(!shown(&s, &c)? && s.apply(&mut c, select()).is_err());
        if driver == "sdrplay" {
            c.hardware.if_mode = 1;
            assert!(!selectable_rate(&c));
        }
        if driver == "rfspace" {
            c.rate = 200000;
            assert_eq!(
                DeviceMenu::read(&c)?.rates,
                vec![800000, 400000, 200000, 100000, 50000]
            );
        }
    }
    Ok(())
}
