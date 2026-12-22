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
    if matches!(c.address.as_str(), "bladerf" | "fobossdr") {
        use crate::source::ClockSource::{External, Onboard};
        k.push(Knob {
            name: "External clock",
            value: i32::from(h.clock_source == Some(External)),
            min: 0,
            max: 1,
            step: 1,
            toggle: true,
            apply: |c, n| c.hardware.clock_source = Some(if n == 1 { External } else { Onboard }),
        });
    }
    if matches!(
        c.address.as_str(),
        "bladerf" | "limesdr" | "pluto-ip" | "plutosdr" | "usrp" | "hackrf"
    ) {
        let (min, max) = match c.address.as_str() {
            "hackrf" => (1_750_000, 28_000_000),
            "pluto-ip" | "plutosdr" => (200_000, 56_000_000),
            "limesdr" => (1_400_000, 130_000_000),
            _ => (1000, 200_000_000),
        };
        k.push(Knob {
            name: "Live bandwidth (Hz)",
            value: h.rf_filter.unwrap_or(c.rate).clamp(min, max) as i32,
            min: min as i32,
            max: max as i32,
            step: 1,
            toggle: false,
            apply: |c, n| {
                c.hardware.rf_filter = Some(n as u32);
                c.hardware.filter_preset = None;
            },
        });
    }
    if c.address == "limesdr" {
        field!(antenna, "Live RX path (0 to 3)", 1, 0, 3, 1);
    }
    if c.address == "harogic" {
        field!(htra_port, "RX port (0 to 5)", 0, 0, 5, 1);
        field!(htra_lo, "LO optimization (0 to 3)", 0, 0, 3, 1);
        switch!(high_linearity, "High linearity");
        k.push(Knob {
            name: "Automatic preamp",
            value: i32::from(h.htra_preamp.unwrap_or(true)),
            min: 0,
            max: 1,
            step: 1,
            toggle: true,
            apply: |c, n| c.hardware.htra_preamp = Some(n == 1),
        });
        k.push(Knob {
            name: "IF AGC",
            value: i32::from(h.htra_if_agc.unwrap_or(true)),
            min: 0,
            max: 1,
            step: 1,
            toggle: true,
            apply: |c, n| c.hardware.htra_if_agc = Some(n == 1),
        });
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
            if c.address == "dlcr" {
                use crate::source::ClockSource::{External, Onboard};
                k.push(Knob {
                    name: "External clock",
                    value: i32::from(h.clock_source == Some(External)),
                    min: 0,
                    max: 1,
                    step: 1,
                    toggle: true,
                    apply: |c, n| {
                        c.hardware.clock_source = Some(if n == 1 { External } else { Onboard })
                    },
                });
            }
            if c.address != "dlcr" {
                use crate::source::{LINEAR, MANUAL, SENSITIVE};
                k.push(Knob {
                    name: "Gain mode (0 sensitive, 1 linear, 2 manual)",
                    value: h.air_mode().into(),
                    min: 0,
                    max: 2,
                    step: 1,
                    toggle: false,
                    apply: |c, n| {
                        let h = &mut c.hardware;
                        h.sensitivity = (n == i32::from(SENSITIVE)).then_some(10);
                        h.lna = None;
                        h.mixer = None;
                        h.lna_agc = false;
                        h.mixer_agc = false;
                        h.vga = (n == i32::from(MANUAL)).then_some(0);
                        c.gain = (n == i32::from(LINEAR)).then_some(10.);
                    },
                });
                match h.air_mode() {
                    SENSITIVE => {
                        field!(sensitivity, "Sensitivity", 10, 0, 21, 1);
                        return k;
                    }
                    LINEAR => {
                        gain!("Linearity", 10, 0, 21);
                        return k;
                    }
                    _ => {
                        switch!(lna_agc, "LNA AGC");
                        switch!(mixer_agc, "Mixer AGC");
                    }
                }
            }
            if !h.lna_agc {
                field!(lna, "LNA", 0, 0, 15, 1);
            }
            if !h.mixer_agc {
                field!(mixer, "Mixer", 0, 0, 15, 1);
            }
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
            if h.lna.is_none() {
                switch!(hf_agc_high, "High HF AGC threshold");
            }
            if h.lna.is_some() {
                field!(lna, "Attenuation (6 dB steps)", 0, 0, 8, 1);
            }
        }
        "sdrplay" => {
            field!(lna, "LNA state", 0, 0, 27, 1);
            switch!(if_agc, "IF AGC");
            if !h.if_agc {
                field!(vga, "IF reduction (dB)", 40, 20, 59, 1);
            } else {
                macro_rules! agc {
                    ($id:ident,$label:literal,$min:expr,$max:expr) => {
                        k.push(Knob {
                            name: $label,
                            value: i32::from(h.agc.$id),
                            min: $min,
                            max: $max,
                            step: 1,
                            toggle: false,
                            apply: |c, n| c.hardware.agc.$id = n as _,
                        })
                    };
                }
                agc!(attack, "Attack (ms)", 0, 65535);
                agc!(decay, "Decay (ms)", 0, 65535);
                agc!(delay, "Decay delay (ms)", 0, 65535);
                agc!(threshold, "Decay threshold (dB)", 0, 100);
                agc!(set_point, "Set point (dBFS)", -60, -20);
            }
            if rsp == Some(2) {
                field!(antenna, "Antenna A/B (0/1)", 0, 0, 1, 1);
            } else if rsp.is_none_or(|m| matches!(m, 4 | 7)) {
                field!(antenna, "Antenna A/B/C (0/1/2)", 0, 0, 2, 1);
            }
            if h.channel == 0 && !c.bias_tee && rsp.is_none_or(|m| matches!(m, 2 | 3)) {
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
            field!(lna, "LNA", 1, 1, 3, 1);
            field!(vga, "VGA", 0, 0, 31, 1);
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
        "pluto-ip" | "plutosdr" | "bladerf" => {
            use crate::source::GainMode;
            let mode = h.mode(c.gain);
            k.push(Knob {
                name: "Gain (1 manual, 2 fast, 3 slow, 4 hybrid)",
                value: mode.blade(),
                min: 1,
                max: 4,
                step: 1,
                toggle: false,
                apply: |c, n| {
                    c.hardware.gain_mode = Some(match n {
                        1 => GainMode::Manual,
                        2 => GainMode::Fast,
                        3 => GainMode::Slow,
                        _ => GainMode::Hybrid,
                    });
                    c.gain = (n == 1).then_some(20.);
                },
            });
            if mode == GainMode::Manual {
                if c.address == "bladerf" {
                    gain!("RX gain (dB)", 30, -15, 60);
                } else {
                    gain!("Gain (dB)", 20, 0, 73);
                }
            }
        }
        "rtlsdr" => {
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

        "limesdr" if h.lime_db => gain!("Gain (dB)", 32, 0, 73),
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

#[test]
fn changing_air_modes_clears_manual_and_agc_settings() {
    let mut c = SourceConfig {
        address: "airspy".into(),
        ..Default::default()
    };
    let set = |c: &mut SourceConfig, name: &str, n| {
        controls(c, None)
            .into_iter()
            .find(|k| k.name.starts_with(name))
            .unwrap()
            .set(c, n)
    };
    assert!(set(&mut c, "Gain mode", 2));
    assert!(set(&mut c, "LNA AGC", 1));
    assert!(!c.hardware.mixer_agc && c.hardware.lna_agc);
    assert!(set(&mut c, "Mixer AGC", 1));
    assert!(set(&mut c, "Gain mode", 0));
    assert!(!c.hardware.mixer_agc && !c.hardware.lna_agc);
    assert!(!set(&mut c, "Sensitivity", 22));
    assert!(set(&mut c, "Sensitivity", 21));
    assert_eq!(c.hardware.sensitivity, Some(21));
    assert!(set(&mut c, "Gain mode", 1));
    assert_eq!((c.hardware.sensitivity, c.gain), (None, Some(10.)));
}

#[test]
fn live_hardware_menu_checks_bounds_and_separates_channels() {
    for id in [
        "hackrf", "limesdr", "bladerf", "pluto-ip", "plutosdr", "usrp", "harogic", "fobossdr",
    ] {
        let mut c = SourceConfig {
            kind: crate::source::Input::Native,
            address: id.into(),
            ..Default::default()
        };
        c.hardware.channel = 1;
        let controls = controls(&c, None);
        assert!(!controls.is_empty(), "{id}");
        for knob in controls {
            let before = c.clone();
            assert!(!knob.set(&mut c, knob.max + 1));
            assert_eq!(before.hardware, c.hardware);
            assert!(knob.set(&mut c, knob.min));
            assert_eq!(c.hardware.channel, 1);
            assert_eq!(c.bias_tee, before.bias_tee);
        }
    }
}
