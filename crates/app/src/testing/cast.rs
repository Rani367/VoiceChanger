//! Forty invented voices with made-up measurements, for tests, pictures and for trying the app
//! without an engine.

use std::sync::Arc;
use vc_core::testing::{Knobs, ToneStudio};
use vc_voice::*;

macro_rules! cast { ($($n:literal $t:literal $l:literal $hz:literal $b:literal $g:literal $br:literal $a:literal $p:ident;)*) => {
    /// Name, tagline, sentence, pitch, breath, grit, brightness, accent, presentation.
    #[allow(clippy::type_complexity)]
    const CAST: &[(&str, &str, &str, f32, f32, f32, f32, &str, Presents)] = &[$(($n, $t, $l, $hz, $b, $g, $br, $a, Presents::$p)),*];
}}

cast! {
    "Osgood" "Cavernous" "Slow and enormous, as if the room is speaking." 76.0 0.15 0.35 0.20 "Irish" Masculine;
    "Bram" "Gravel, patient" "Rough at the edges and never in a hurry." 80.0 0.20 0.95 0.25 "Australian" Masculine;
    "Thane" "Dark, level" "A flat calm with a lot of weight under it." 84.0 0.10 0.40 0.30 "American" Masculine;
    "Marlow" "Low, close" "Leans into the microphone and keeps a secret." 88.0 0.75 0.30 0.35 "English" Masculine;
    "Ruben" "Broad, warm" "Tells the same story twice and you let him." 92.0 0.25 0.25 0.45 "Irish" Masculine;
    "Casimir" "Velvet" "Smooth all the way down, with no rough patch." 96.0 0.40 0.05 0.40 "Canadian" Masculine;
    "Hollis" "Dry, wry" "Every sentence lands a beat later than expected." 100.0 0.20 0.55 0.50 "Scottish" Masculine;
    "Dov" "Sturdy" "Plain, solid and easy to trust." 104.0 0.12 0.30 0.50 "English" Masculine;
    "Lazlo" "Smoky" "Late evening, last table, one more question." 108.0 0.60 0.75 0.40 "Hungarian" Masculine;
    "Anselm" "Measured" "Reads the small print aloud and makes it clear." 112.0 0.15 0.10 0.55 "Welsh" Masculine;
    "Corin" "Easy, open" "Sounds like he is already on your side." 116.0 0.30 0.12 0.65 "Irish" Masculine;
    "Weston" "Crisp" "Clean consonants, short vowels, no filler." 120.0 0.08 0.15 0.80 "Australian" Masculine;
    "Teo" "Bright, quick" "Talks with his hands, even on a call." 125.0 0.18 0.18 0.85 "American" Masculine;
    "Ishaan" "Clear, even" "Steady pace and a very clean top end." 129.0 0.12 0.08 0.75 "Indian" Masculine;
    "Fenn" "Boyish" "Half a laugh is always on the way." 134.0 0.35 0.20 0.80 "Irish" Masculine;
    "Quill" "Reedy" "Thin, bookish and precise." 139.0 0.25 0.45 0.90 "Canadian" Masculine;
    "Ellery" "In between" "Could be anyone, and that is the point." 145.0 0.30 0.10 0.60 "Scottish" Between;
    "Sol" "Sunny" "Every line goes up at the end." 150.0 0.20 0.12 0.90 "English" Between;
    "Ash" "Husky" "Soft start, rough finish." 155.0 0.70 0.70 0.45 "Indian" Between;
    "Rune" "Cool, flat" "Keeps the temperature low on purpose." 160.0 0.15 0.15 0.50 "Welsh" Between;
    "Imogen" "Rich, low" "A deep alto that fills a doorway." 165.0 0.25 0.15 0.45 "Irish" Feminine;
    "Vesper" "Hushed" "Almost a whisper, but you hear every word." 170.0 0.95 0.10 0.40 "Australian" Feminine;
    "Noor" "Warm, sure" "Explains hard things without slowing down." 175.0 0.25 0.08 0.65 "American" Feminine;
    "Delphine" "Silky" "Long vowels, soft landings." 180.0 0.55 0.05 0.60 "French" Feminine;
    "Greta" "Firm" "Says it once." 185.0 0.08 0.25 0.70 "German" Feminine;
    "Saoirse" "Lilting" "The melody arrives before the meaning." 190.0 0.30 0.08 0.80 "Irish" Feminine;
    "Juno" "Bold" "Front of the stage, no monitor needed." 195.0 0.10 0.35 0.85 "Scottish" Feminine;
    "Maren" "Sea-worn" "Salt in it, and a long view." 199.0 0.45 0.60 0.55 "English" Feminine;
    "Odile" "Poised" "Each word set down like a glass." 204.0 0.20 0.05 0.75 "Indian" Feminine;
    "Tamsin" "Playful" "You can hear the raised eyebrow." 209.0 0.22 0.15 0.90 "Welsh" Feminine;
    "Ione" "Airy" "More breath than voice, in a good way." 214.0 0.90 0.05 0.70 "Irish" Feminine;
    "Priya" "Polished" "Ready for broadcast at any hour." 219.0 0.12 0.05 0.85 "Indian" Feminine;
    "Wren" "Small, bright" "Quick, light and close to the mic." 225.0 0.35 0.10 0.95 "American" Feminine;
    "Calla" "Gentle" "Unhurried and kind, good for long listening." 231.0 0.60 0.05 0.60 "English" Feminine;
    "Birdie" "Chatty" "Three thoughts in one breath." 238.0 0.25 0.18 0.95 "Irish" Feminine;
    "Lumi" "Glassy" "Clear as a struck glass, and as brief." 245.0 0.30 0.02 1.00 "Canadian" Feminine;
    "Pia" "Sweet" "Rounded, sugared, slightly too cheerful." 253.0 0.35 0.05 0.90 "Scottish" Feminine;
    "Zuzu" "Mischief" "Up to something and enjoying it." 262.0 0.28 0.30 0.95 "English" Feminine;
    "Tansy" "Elfin" "Tiny, nimble, faintly unreal." 274.0 0.50 0.08 0.95 "Indian" Feminine;
    "Pip" "Tiny" "The smallest voice in the building." 290.0 0.40 0.05 1.00 "Welsh" Feminine;
}

/// The engines of the [`ToneStudio`], under names that look like a real library.
pub struct ShowStudio {
    engines: ToneStudio,
    cast: Vec<VoiceInfo>,
    starters: Vec<VoiceId>,
    /// The voices are shown, but their models are missing: what every attempt answers.
    broken: Option<VoiceError>,
}

impl ShowStudio {
    /// `count` voices; beyond forty, names repeat with a number and other measurements.
    pub fn new(count: usize) -> Self {
        Self { engines: ToneStudio::default(), cast: (0..count).map(invented).collect(), starters: Vec::new(), broken: None }
    }
    /// The voices that come with the app, still answering with tones.
    pub fn library() -> Self {
        let l = library::Library::built_in();
        Self { engines: ToneStudio::default(), cast: l.entries.iter().map(|e| e.info.clone()).collect(), starters: l.starters().cloned().collect(), broken: None }
    }
    /// As the app is with a [`crate::silent::SilentStudio`].
    pub fn broken(why: VoiceError) -> Self {
        Self { broken: Some(why), ..Self::library() }
    }
    fn works(&self) -> Result<()> {
        self.broken.clone().map_or(Ok(()), Err)
    }
    pub fn knobs(&self) -> Arc<Knobs> {
        self.engines.knobs.clone()
    }
}

fn invented(i: usize) -> VoiceInfo {
    let (name, tagline, about, hz, breath, grit, brightness, accent, presents) = CAST[i % CAST.len()];
    let round = i / CAST.len();
    let (name, hz) = if round == 0 { (name.to_string(), hz) } else { (format!("{name} {}", round + 1), hz * (1.0 + 0.011 * round as f32)) };
    let vary = |x: f32, k: usize| (x + ((round * k) % 7) as f32 * 0.09).min(1.0);
    VoiceInfo {
        id: VoiceId(name.to_lowercase().replace(' ', "-").into()),
        name,
        tagline: tagline.into(),
        about: about.into(),
        presents,
        accent: accent.into(),
        kind: Kind::Human,
        pitch: PitchRange { low: hz * 0.82, median: hz, high: hz * 1.32 },
        traits: Traits { breath: vary(breath, 2), grit: vary(grit, 3), brightness: vary(brightness, 5) },
        provenance: Provenance {
            source: "Invented for this preview".into(),
            license: "None needed".into(),
            attribution: String::new(),
            consent: "Nobody's recording was used".into(),
        },
    }
}

impl Studio for ShowStudio {
    fn voices(&self) -> Arc<[Arc<Voice>]> {
        let tone = |(i, info): (usize, &VoiceInfo)| {
            let data = VoiceData { engine: "tone".into(), vectors: vec![vec![ToneStudio::tone(i % 40) as f32].into()] };
            Arc::new(Voice { info: info.clone(), data })
        };
        self.cast.iter().enumerate().map(tone).collect()
    }
    fn starters(&self) -> Vec<VoiceId> {
        self.starters.clone()
    }
    fn live(&self, q: Quality) -> Result<Box<dyn LiveEngine>> {
        self.works()?;
        self.engines.live(q)
    }
    fn live_larger(&self, q: Quality, step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        self.works()?;
        self.engines.live_larger(q, step)
    }
    fn file(&self) -> Result<Box<dyn FileEngine>> {
        self.works()?;
        self.engines.file()
    }
    fn file_as_live(&self) -> Result<Box<dyn FileEngine>> {
        self.works()?;
        self.engines.file_as_live()
    }
    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice> {
        self.works()?;
        self.engines.clone_voice(audio, rate, info)
    }
    fn clone_voice_while(&self, audio: &[f32], rate: u32, info: VoiceInfo, progress: &mut dyn FnMut(f32) -> std::ops::ControlFlow<()>) -> Result<Voice> {
        self.works()?;
        self.engines.clone_voice_while(audio, rate, info, progress)
    }
    fn blend(&self, parts: &[(Arc<Voice>, f32)], info: VoiceInfo) -> Result<Voice> {
        self.works()?;
        self.engines.blend(parts, info)
    }
}
