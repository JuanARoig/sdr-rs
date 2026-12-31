use crate::decoder::Kind;
use serde::{Deserialize, Serialize};

/// Persistent, opt-in receiver functions. Executable paths are supplied separately after approval.
#[derive(Debug, Clone, Serialize, Deserialize, clap::Args)]
#[serde(default)]
pub struct Options {
    #[arg(skip)]
    pub recorder_name: String,
    /// Monitor up to six in-band channels. One "MHz AM|CH|NFM|WFM name" per line.
    #[arg(long,default_value_t=String::new())]
    pub monitor_group: String,
    /// Manual group threshold in dBFS when automatic squelch is off.
    #[arg(long,default_value_t=-55.,allow_negative_numbers=true)]
    pub group_gate: f32,
    /// Synchronous AM with adaptive interference rejection and speech hold.
    #[arg(long)]
    pub air_voice: bool,
    #[arg(skip)]
    pub decoder_name: String,
    #[arg(skip)]
    pub decoder_disabled: bool,
    #[arg(long)]
    pub rig_meteor: Option<usize>,
    /// One-based VFO for rigctl. Zero keeps the rig client on center and server on VFO 1.
    #[arg(long, default_value_t = 0)]
    pub rig_vfo: usize,
    #[arg(long)]
    pub rig_server_manual: bool,
    #[arg(long)]
    pub rig_client_manual: bool,
    /// Preferred speaker rates keyed by CPAL device name (empty for default).
    #[arg(skip)]
    pub speaker_rates: std::collections::BTreeMap<String, u32>,
    /// Rigctl recording target, 0 for main, 1 and up for extra recorders.
    #[arg(long, default_value_t = 0)]
    pub rig_recorder: usize,
    /// Output JSON with vfo, address, udp, iq, sample, rate and mono. VFOs start at 1.
    /// Set vfo to 0 and iq to true for full-band I/Q. Repeatable.
    #[arg(long="channel-stream",value_parser=parse_route)]
    pub streams: Vec<crate::stream::Route>,

    #[arg(long, default_value_t = 0)]
    pub meteor_turns: u8,
    #[arg(long)]
    pub meteor_conjugate: bool,
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    pub meteor_offset: i32,
    #[arg(long, default_value_t = 0.15)]
    pub atv_level: f32,
    #[arg(long, default_value_t = 0.09)]
    pub atv_horizontal: f32,
    #[arg(long, default_value_t = 0)]
    pub atv_vertical: usize,
    #[arg(long)]
    pub atv_invert: bool,
    #[arg(long)]
    pub atv_scope: bool,
    #[arg(long="decoder-instance",value_parser=parse_decoder)]
    pub decoders: Vec<DecoderProfile>,
    #[arg(long="recorder-instance",value_parser=parse_recorder)]
    pub recorders: Vec<RecorderProfile>,

    #[arg(long, default_value_t = 1280)]
    pub udp_packet: usize,
    #[arg(long, value_enum, default_value = "i16")]
    pub udp_audio_format: crate::stream::Sample,
    #[arg(long, value_enum, default_value = "f32")]
    pub udp_iq_format: crate::stream::Sample,
    #[arg(long)]
    pub udp_mono: bool,
    #[arg(long, default_value_t = 48000)]
    pub network_rate: u32,
    #[arg(long, default_value_t = 48000)]
    pub portaudio_rate: u32,
    #[arg(long)]
    pub portaudio_device: Option<i32>,
    #[arg(long)]
    pub rig_lock_frequency: bool,
    #[arg(long)]
    pub rig_lock_center: bool,
    #[arg(long)]
    pub rig_lock_mode: bool,
    #[arg(long)]
    pub rig_lock_power: bool,

    /// Front-end decimation, power of two up to 64.
    #[arg(long, default_value_t = 1)]
    pub decimate: u32,
    /// Add this offset in Hz to the displayed center to tune a converter.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    pub converter: i64,
    /// Stream only this channel (one-based) to TCP/UDP I/Q destinations.
    #[arg(long)]
    pub iq_vfo: Option<usize>,
    #[arg(long, default_value_t = 48000)]
    pub iq_rate: u32,
    /// External rigctld to follow, or control when the center is changed.
    #[arg(long, default_value = "")]
    pub rig_client: String,
    /// Fixed physical IF for a panadapter. Zero tracks the external dial directly.
    #[arg(long, default_value_t = 0)]
    pub rig_if: u64,
    /// Allow remote recording under this directory only.
    #[arg(long, default_value = "")]
    pub rig_record_dir: String,
    #[arg(long, value_enum, default_value = "off")]
    pub decoder: Kind,
    #[arg(long, default_value_t = 1)]
    pub decoder_vfo: usize,
    /// Play DAB audio with the installed sdr-rs-dab helper.
    #[arg(long)]
    #[serde(skip)]
    pub dab_audio: bool,
    #[arg(long, default_value = "")]
    pub dab_service: String,
    /// Send Falcon 9 video to a local ffplay process (desktop only).
    #[arg(long)]
    #[serde(skip)]
    pub falcon_live: bool,
    /// Save Falcon 9 GPS messages to a new text file.
    #[arg(long, default_value = "")]
    pub falcon_log: String,
    /// Soft symbols (Meteor), PGM frames (ATV), or decoded pages (POCSAG).
    #[arg(long, default_value = "")]
    pub decoder_out: String,
    #[arg(long, default_value_t = 1200)]
    pub pager_baud: u32,
    #[arg(long, default_value_t = 72000)]
    pub meteor_baud: u32,
    #[arg(long)]
    pub oqpsk: bool,
    #[arg(long)]
    pub meteor_broken: bool,
    #[arg(long)]
    pub atv_interlace: bool,
    #[arg(long)]
    pub ntsc: bool,
    /// Discord application ID. Empty disables local Rich Presence.
    #[arg(long, default_value = "")]
    pub discord_id: String,
    /// Use a desktop PortAudio device instead of CPAL.
    #[arg(long)]
    pub portaudio: bool,
    /// Trusted native I/Q source plugin. Use with the default demo input.
    #[arg(long)]
    #[serde(skip)]
    pub plugin_source: Option<String>,
    /// Absolute paths to trusted sdr-rs DSP plugins, in processing order.
    #[arg(long = "plugin")]
    #[serde(skip)]
    pub plugins: Vec<String>,
    /// Load trusted SDR++ module ID=instance via the installed SDR++ GUI.
    #[arg(long = "sdrpp-plugin")]
    #[serde(skip)]
    pub sdrpp_plugins: Vec<String>,
    /// Optional return from SDR_RS_BRIDGE_MODULE. Comma-separated iq, audio=Voice, audio2=Weather.
    #[arg(long, default_value = "")]
    pub sdrpp_return: String,
    #[arg(skip)]
    #[serde(skip)]
    pub view_port: Option<u16>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            recorder_name: String::new(),
            monitor_group: String::new(),
            group_gate: -55.,
            air_voice: false,
            decoder_name: String::new(),
            decoder_disabled: false,
            rig_meteor: None,
            streams: vec![],
            speaker_rates: Default::default(),
            rig_vfo: 0,
            rig_client_manual: false,
            rig_server_manual: false,
            rig_recorder: 0,
            meteor_turns: 0,
            meteor_conjugate: false,
            meteor_offset: 0,
            atv_level: 0.15,
            atv_horizontal: 0.09,
            atv_vertical: 0,
            atv_invert: false,
            atv_scope: false,
            decoders: vec![],
            recorders: vec![],
            udp_packet: 1280,
            udp_audio_format: crate::stream::Sample::I16,
            udp_iq_format: crate::stream::Sample::F32,
            udp_mono: false,
            network_rate: 48000,
            portaudio_rate: 48000,
            portaudio_device: None,
            rig_lock_frequency: false,
            rig_lock_center: false,
            rig_lock_mode: false,
            rig_lock_power: false,
            decimate: 1,
            converter: 0,
            iq_vfo: None,
            iq_rate: 48000,
            rig_client: String::new(),
            rig_if: 0,
            rig_record_dir: String::new(),
            decoder: Kind::Off,
            decoder_vfo: 1,
            dab_audio: false,
            dab_service: String::new(),
            falcon_live: false,
            falcon_log: String::new(),
            decoder_out: String::new(),
            pager_baud: 1200,
            meteor_baud: 72000,
            oqpsk: false,
            meteor_broken: false,
            atv_interlace: false,
            ntsc: false,
            discord_id: String::new(),
            portaudio: false,
            plugin_source: None,
            plugins: vec![],
            sdrpp_plugins: vec![],
            sdrpp_return: String::new(),
            view_port: None,
        }
    }
}
impl Options {
    pub fn idle_safe(&self) -> bool {
        self.rig_client.is_empty()
            && self.streams.iter().all(|r| r.output.address.is_empty())
            && self.plugin_source.is_none()
            && self.plugins.is_empty()
            && self.sdrpp_plugins.is_empty()
            && self.discord_id.is_empty()
            && self.decoder == Kind::Off
            && self.decoders.is_empty()
            && self.recorders.is_empty()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct DecoderProfile {
    #[serde(skip)]
    pub dab_audio: bool,
    #[serde(default)]
    pub dab_service: String,
    pub name: String,
    #[serde(skip)]
    pub falcon_live: bool,
    pub falcon_log: String,
    pub meteor_turns: u8,
    pub meteor_conjugate: bool,
    pub meteor_offset: i32,
    pub atv_level: f32,
    pub atv_horizontal: f32,
    pub atv_vertical: usize,
    pub atv_invert: bool,
    pub atv_scope: bool,
    pub enabled: bool,
    pub decoder: Kind,
    pub decoder_vfo: usize,
    pub decoder_out: String,
    pub pager_baud: u32,
    pub meteor_baud: u32,
    pub oqpsk: bool,
    pub meteor_broken: bool,
    pub atv_interlace: bool,
    pub ntsc: bool,
}
impl Default for DecoderProfile {
    fn default() -> Self {
        Self::capture(&Options::default())
    }
}
impl DecoderProfile {
    pub fn capture(o: &Options) -> Self {
        Self {
            enabled: !o.decoder_disabled,
            name: o.decoder_name.clone(),
            decoder: o.decoder,
            decoder_vfo: o.decoder_vfo,
            dab_audio: o.dab_audio,
            dab_service: o.dab_service.clone(),
            falcon_live: o.falcon_live,
            falcon_log: o.falcon_log.clone(),
            decoder_out: o.decoder_out.clone(),
            pager_baud: o.pager_baud,
            meteor_baud: o.meteor_baud,
            oqpsk: o.oqpsk,
            meteor_broken: o.meteor_broken,
            atv_interlace: o.atv_interlace,
            ntsc: o.ntsc,
            meteor_turns: o.meteor_turns,
            meteor_conjugate: o.meteor_conjugate,
            meteor_offset: o.meteor_offset,
            atv_level: o.atv_level,
            atv_horizontal: o.atv_horizontal,
            atv_vertical: o.atv_vertical,
            atv_invert: o.atv_invert,
            atv_scope: o.atv_scope,
        }
    }
    pub fn options(&self) -> Options {
        Options {
            decoder_name: self.name.clone(),
            decoder_disabled: !self.enabled,
            decoder: self.decoder,
            decoder_vfo: self.decoder_vfo,
            dab_audio: self.dab_audio,
            dab_service: self.dab_service.clone(),
            falcon_live: self.falcon_live,
            falcon_log: self.falcon_log.clone(),
            decoder_out: self.decoder_out.clone(),
            pager_baud: self.pager_baud,
            meteor_baud: self.meteor_baud,
            oqpsk: self.oqpsk,
            meteor_broken: self.meteor_broken,
            atv_interlace: self.atv_interlace,
            ntsc: self.ntsc,
            meteor_turns: self.meteor_turns,
            meteor_conjugate: self.meteor_conjugate,
            meteor_offset: self.meteor_offset,
            atv_level: self.atv_level,
            atv_horizontal: self.atv_horizontal,
            atv_vertical: self.atv_vertical,
            atv_invert: self.atv_invert,
            atv_scope: self.atv_scope,
            ..Default::default()
        }
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct RecorderProfile {
    pub name: String,
    pub template: String,
    pub utc: bool,
    pub baseband: bool,
    pub enabled: bool,
    pub audio: String,
    pub iq: String,
    pub options: crate::sink::RecordOptions,
}
fn parse_decoder(s: &str) -> Result<DecoderProfile, String> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}
fn parse_recorder(s: &str) -> Result<RecorderProfile, String> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}

fn parse_route(s: &str) -> Result<crate::stream::Route, String> {
    let r: crate::stream::Route = serde_json::from_str(s).map_err(|e| e.to_string())?;
    if r.output.address.trim().is_empty() {
        return Err("Missing stream address".into());
    }
    Ok(r)
}

/// Additional recorder and decoder slots and per-host plugin instances.
pub const MAX_INSTANCES: usize = 32;
