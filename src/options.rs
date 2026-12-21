use crate::decoder::Kind;
use serde::{Deserialize, Serialize};

/// Persistent, opt-in receiver functions. Executable paths are session-only.
#[derive(Debug, Clone, Serialize, Deserialize, clap::Args)]
#[serde(default)]
pub struct Options {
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
    pub ntsc: bool,
    /// Discord application ID. Empty disables local Rich Presence.
    #[arg(long, default_value = "")]
    pub discord_id: String,
    /// Use a desktop PortAudio device instead of CPAL.
    #[arg(long)]
    pub portaudio: bool,
    /// Absolute paths to trusted sdr-rs DSP plugins, in processing order.
    #[arg(long = "plugin")]
    #[serde(skip)]
    pub plugins: Vec<String>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            decimate: 1,
            converter: 0,
            iq_vfo: None,
            iq_rate: 48000,
            rig_client: String::new(),
            rig_if: 0,
            rig_record_dir: String::new(),
            decoder: Kind::Off,
            decoder_vfo: 1,
            decoder_out: String::new(),
            pager_baud: 1200,
            meteor_baud: 72000,
            oqpsk: false,
            ntsc: false,
            discord_id: String::new(),
            portaudio: false,
            plugins: vec![],
        }
    }
}
impl Options {
    pub fn idle_safe(&self) -> bool {
        self.rig_client.is_empty()
            && self.plugins.is_empty()
            && self.discord_id.is_empty()
            && self.decoder == Kind::Off
    }
}
