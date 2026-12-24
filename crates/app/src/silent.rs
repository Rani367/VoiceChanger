//! Stands in for the voice engine when its files are missing or damaged: every voice is shown, none speaks, and
//! every attempt says why.

use std::sync::Arc;
use vc_voice::{Best, FileEngine, LiveEngine, Quality, Result, Studio, Voice, VoiceData, VoiceError, VoiceInfo, library::Library};

pub struct SilentStudio(pub VoiceError);

impl Studio for SilentStudio {
    fn voices(&self) -> Arc<[Arc<Voice>]> {
        let silent = |e: &vc_voice::library::Entry| Arc::new(Voice { info: e.info.clone(), data: VoiceData { engine: "none".into(), vectors: Vec::new() } });
        Library::built_in().entries.iter().map(silent).collect()
    }
    fn best(&self) -> Vec<Best> {
        Library::built_in().best.clone()
    }
    fn live(&self, _: Quality) -> Result<Box<dyn LiveEngine>> {
        Err(self.0.clone())
    }
    fn file(&self) -> Result<Box<dyn FileEngine>> {
        Err(self.0.clone())
    }
    fn clone_voice(&self, _: &[f32], _: u32, _: VoiceInfo) -> Result<Voice> {
        Err(self.0.clone())
    }
    fn blend(&self, _: &[(Arc<Voice>, f32)], _: VoiceInfo) -> Result<Voice> {
        Err(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voices_are_shown_but_say_what_is_wrong() {
        let why = VoiceError::Model("content.onnx is missing".into());
        let s = SilentStudio(why.clone());
        assert!(s.voices().len() > 100 && s.best() == Library::built_in().best);
        assert_eq!(s.live(Quality::Best).err(), Some(why.clone()));
        assert_eq!(s.file().err(), Some(why));
    }
}
