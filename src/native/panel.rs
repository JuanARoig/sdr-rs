//! One control table for the local GUI and the remote SmGui menu.
//! Power, filesystem paths, endpoints and device selection stay local.
use super::SourceConfig;
pub(crate) struct Knob {
    pub name: &'static str,
    pub value: i32,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub toggle: bool,
    apply: fn(&mut SourceConfig, i32),
}
impl Knob {
    pub fn set(&self, c: &mut SourceConfig, n: i32) -> bool {
        if !(self.min..=self.max).contains(&n) || (n - self.min) % self.step != 0 {
            return false;
        }
        (self.apply)(c, n);
        true
    }
}
pub(crate) fn controls(c: &SourceConfig, rsp: Option<u8>) -> Vec<Knob> {
    let mut k = vec![];
    let h = &c.hardware;
    macro_rules! field {
        ($id:ident,$name:literal,$base:expr,$min:expr,$max:expr,$step:expr) => {
            k.push(Knob {
                name: $name,
                value: h.$id.unwrap_or($base) as i32,
                min: $min,
                max: $max,
                step: $step,
                toggle: false,
                apply: |c, n| c.hardware.$id = Some(n as u8),
            })
        };
    }
    macro_rules! switch {
        ($id:ident,$name:literal) => {
            k.push(Knob {
                name: $name,
                value: h.$id as i32,
                min: 0,
                max: 1,
                step: 1,
                toggle: true,
                apply: |c, n| c.hardware.$id = n != 0,
            })
        };
    }
    macro_rules! gain {
        ($name:literal,$base:expr,$min:expr,$max:expr) => {
            k.push(Knob {
                name: $name,
                value: c.gain.unwrap_or($base as f32).round() as i32,
                min: $min,
                max: $max,
                step: 1,
                toggle: false,
                apply: |c, n| c.gain = Some(n as f32),
            })
        };
    }
    match c.address.as_str() {
        "hackrf" => {
            field!(lna, "LNA", 16, 0, 40, 8);
            field!(vga, "VGA", 20, 0, 62, 2);
            switch!(amp, "Amplifier");
        }
        "airspy" | "hydrasdr" | "dlcr" => {
            if c.address == "hydrasdr" {
                field!(antenna, "RF port", 0, 0, 2, 1);
            }
            if c.address != "dlcr" {
                gain!("Linearity", 10, 0, 21);
                k.last_mut().unwrap().apply = |c, n| {
                    c.gain = Some(n as f32);
                    let h = &mut c.hardware;
                    h.lna = None;
                    h.mixer = None;
                    h.vga = None;
                };
            }
            field!(lna, "LNA", 0, 0, 15, 1);
            field!(mixer, "Mixer", 0, 0, 15, 1);
            field!(vga, "VGA", 0, 0, 15, 1);
        }
        "airspyhf" => {
            switch!(amp, "HF amplifier");
            k.push(Knob {
                name: "HF AGC",
                value: h.lna.is_none() as i32,
                min: 0,
                max: 1,
                step: 1,
                toggle: true,
                apply: |c, n| c.hardware.lna = (n == 0).then_some(0),
            });
            if h.lna.is_some() {
                field!(lna, "Attenuation (6 dB steps)", 0, 0, 8, 1);
            }
        }
        "sdrplay" => {
            field!(lna, "LNA state", 0, 0, 27, 1);
            switch!(if_agc, "IF AGC");
            if !h.if_agc {
                field!(vga, "IF reduction (dB)", 40, 20, 59, 1);
            }
            if rsp == Some(2) {
                field!(antenna, "Antenna A/B (0/1)", 0, 0, 1, 1);
            } else if rsp.is_none_or(|m| matches!(m, 4 | 7)) {
                field!(antenna, "Antenna A/B/C (0/1/2)", 0, 0, 2, 1);
            }
            if !c.bias_tee && rsp.is_none_or(|m| matches!(m, 2 | 3)) {
                switch!(high_z, "High impedance input");
            }
            if rsp.is_none_or(|m| matches!(m, 2 | 3 | 4 | 6 | 7 | 255)) {
                switch!(notch, "FM/MW notch");
            }
            if rsp.is_none_or(|m| matches!(m, 3 | 4 | 6 | 7 | 255)) {
                switch!(dab_notch, "DAB notch");
            }
        }
        "fobossdr" => {
            field!(lna, "LNA", 0, 0, 2, 1);
            field!(vga, "VGA", 0, 0, 15, 1);
        }
        "perseus" => {
            field!(lna, "Attenuation (dB)", 0, 0, 30, 10);
            switch!(dither, "ADC dither");
            switch!(preselector, "Preselector");
            switch!(amp, "Preamplifier");
        }
        "rfspace" => {
            field!(antenna, "Antenna", 0, 0, 1, 1);
            gain!("Gain (dB)", 0, -30, 0);
        }
        "hermes" => gain!("LNA gain", 0, 0, 60),
        "rfnm" => {
            gain!("Gain (dB)", 0, -60, 60);
            switch!(notch, "FM notch");
        }
        "rtlsdr" | "pluto-ip" => {
            k.push(Knob {
                name: "Auto gain",
                value: c.gain.is_none() as i32,
                min: 0,
                max: 1,
                step: 1,
                toggle: true,
                apply: |c, n| c.gain = (n == 0).then_some(20.),
            });
            if c.gain.is_some() {
                gain!(
                    "Tuner gain (dB)",
                    20,
                    0,
                    if c.address == "rtlsdr" { 50 } else { 73 }
                );
            }
        }
        "bladerf" => gain!("RX gain (dB)", 30, -15, 60),
        "limesdr" => gain!("Normalized gain (%)", 50, 0, 100),
        "usrp" => gain!("RX gain (dB)", 0, 0, 100),
        "harogic" => gain!("Reference level (dBm)", -20, -100, 20),
        "kcsdr" => {
            field!(lna, "Attenuation", 0, 0, 31, 1);
            field!(vga, "Amp gain", 0, 0, 31, 1);
            field!(mixer, "External gain", 0, 0, 31, 1);
        }
        _ => {}
    }
    k
}

#[test]
fn rsp_panel_tracks_model_and_antenna_power() {
    let mut cfg = SourceConfig {
        address: "sdrplay".into(),
        ..Default::default()
    };
    let has = |c: &SourceConfig, m, name| controls(c, Some(m)).iter().any(|k| k.name == name);
    assert!(!has(&cfg, 1, "FM/MW notch"));
    assert!(has(&cfg, 2, "Antenna A/B (0/1)"));
    assert!(!has(&cfg, 2, "DAB notch"));
    assert!(has(&cfg, 7, "DAB notch"));
    assert!(has(&cfg, 3, "High impedance input"));
    cfg.bias_tee = true;
    assert!(!has(&cfg, 3, "High impedance input"));
}
