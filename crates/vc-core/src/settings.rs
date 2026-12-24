//! What is remembered between starts.

use crate::{
    chain::Cleanup,
    keys::Hotkeys,
    state::{Choice, Export, Pad, Preset, Size, TakeId, Tuning, Volumes, Way},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vc_voice::{PitchRange, Quality, VoiceId};

pub const VERSION: u64 = 1;

/// Every field has a default, so one that is missing or damaged costs only itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub welcomed: bool,
    /// The take from the first run: previews play it in other voices.
    pub first_take: Option<TakeId>,
    pub own_pitch: Option<PitchRange>,
    pub voice: Option<VoiceId>,
    pub tunings: BTreeMap<VoiceId, Tuning>,
    pub favourites: Vec<VoiceId>,
    /// The whole library is open, not only the best voices.
    pub all_voices: bool,
    pub recents: Vec<VoiceId>,
    pub presets: Vec<Preset>,
    /// `None`: decided by `loads`.
    pub quality: Option<Quality>,
    /// Computing time of Fastest, Balanced and Best on this computer, in percent of real time.
    pub loads: Option<[u32; 3]>,
    /// Steps of more time that the voice needed last time, beside the programs that usually run.
    pub step: usize,
    pub cleanup: Cleanup,
    /// What the automatic level found for each microphone, dB. A good start next time.
    pub gains: BTreeMap<String, f32>,
    pub microphone: Choice,
    pub headphones: Choice,
    /// Output that carries the voice to other apps, when it is not our own virtual microphone.
    pub cable: Option<String>,
    /// Outputs of which the user said whether others can hear them.
    pub private: BTreeMap<String, bool>,
    pub pads: Vec<Pad>,
    pub volumes: Volumes,
    pub hotkeys: Hotkeys,
    pub export: Export,
    pub way: Way,
    pub size: Size,
}
