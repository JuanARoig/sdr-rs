//! Key settings by physical receiver, keeping the current dial and transport.
use super::*;
use crate::source::SourceConfig;
use std::collections::BTreeMap;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Profiles(BTreeMap<String, SourceConfig>);

pub(super) fn key(src: &SourceConfig, devices: &[String]) -> Option<String> {
    let h = &src.hardware;
    let id = match src.kind {
        Input::Rtl => {
            let name = devices.get(src.device)?.split_once(" · ")?.1;
            // Identical serial strings are common on factory RTL sticks.
            if devices
                .iter()
                .filter(|s| s.split_once(" · ").is_some_and(|(_, n)| n == name))
                .count()
                > 1
            {
                format!("{name}/{}", src.device)
            } else {
                name.into()
            }
        }
        Input::Native if !crate::native::hosted(&src.address) => {
            format!("{}:{}:{}:{}", src.address, h.serial, h.endpoint, src.device)
        }
        Input::Soapy => src.address.clone(),
        Input::Soundcard => src.address.clone(),
        _ => return None,
    };
    Some(format!("{:?}:{id}:{}", src.kind, h.channel))
}
impl Profiles {
    fn save(&mut self, id: String, src: &SourceConfig) {
        if self.0.len() >= 256 && !self.0.contains_key(&id) {
            return;
        }
        let mut saved = src.clone();
        saved.bias_tee = false;
        saved.remote_setup = false;
        self.0.insert(id, saved);
    }
    pub fn remember(&mut self, src: &SourceConfig, names: &[String]) {
        if let Some(id) = key(src, names) {
            self.save(id, src);
        }
    }
    pub fn select(
        &mut self,
        old: &SourceConfig,
        previous: Option<String>,
        src: &mut SourceConfig,
        names: &[String],
    ) -> bool {
        let next = key(src, names);
        if next == previous {
            return false;
        }
        if let Some(id) = previous {
            self.save(id, old);
        }
        src.bias_tee = false;
        let Some(saved) = next.and_then(|id| self.0.get(&id)) else {
            return false;
        };
        if saved.kind != src.kind || crate::source::validate_rate(saved.rate).is_err() {
            return false;
        }
        src.rate = saved.rate;
        src.gain = saved.gain;
        src.ppm = saved.ppm;
        src.direct = saved.direct;
        src.offset_tuning = saved.offset_tuning;
        src.digital_agc = saved.digital_agc;
        let h = &mut src.hardware;
        *h = crate::source::Hardware {
            serial: h.serial.clone(),
            endpoint: h.endpoint.clone(),
            channel: h.channel,
            ..saved.hardware.clone()
        };
        true
    }
}
#[test]
fn profiles_follow_serial_without_power_or_retune() {
    let mut profiles = Profiles::default();
    let mut a = SourceConfig {
        kind: Input::Rtl,
        bias_tee: true,
        gain: Some(25.),
        ..Default::default()
    };
    profiles.remember(&a, &["0 · RTL A".into()]);
    a.device = 1;
    a.center = 99900000;
    a.gain = None;
    let mut restored: Profiles =
        serde_json::from_str(&serde_json::to_string(&profiles).unwrap()).unwrap();
    assert!(restored.select(
        &SourceConfig::default(),
        None,
        &mut a,
        &["0 · RTL B".into(), "1 · RTL A".into()]
    ));
    assert_eq!(
        (a.center, a.device, a.gain, a.bias_tee),
        (99900000, 1, Some(25.), false)
    );
}

#[test]
fn profiles_keep_distinct_receivers_and_output_rates() {
    let mut prefs = Preferences::default();
    prefs
        .settings
        .extra
        .speaker_rates
        .insert("USB".into(), 44100);
    prefs
        .settings
        .extra
        .speaker_rates
        .insert("Built in".into(), 96000);
    let mut a = SourceConfig {
        kind: Input::Native,
        address: "hydrasdr".into(),
        ..Default::default()
    };
    a.hardware.serial = "alpha".into();
    a.hardware.sensitivity = Some(13);
    prefs.receivers.remember(&a, &[]);
    let mut b = a.clone();
    b.hardware.serial = "beta".into();
    b.hardware.sensitivity = None;
    b.hardware.lna_agc = true;
    b.hardware.vga = Some(9);
    let mut restored: Preferences =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    let mut current = b.clone();
    current.hardware.serial = "alpha".into();
    assert!(
        restored
            .receivers
            .select(&b, key(&b, &[]), &mut current, &[])
    );
    assert_eq!(current.hardware, a.hardware);
    current.hardware.serial = "beta".into();
    assert!(
        restored
            .receivers
            .select(&a, key(&a, &[]), &mut current, &[])
    );
    assert_eq!(current.hardware, b.hardware);
    assert_eq!(
        restored.settings.extra.speaker_rates,
        prefs.settings.extra.speaker_rates
    );
}
