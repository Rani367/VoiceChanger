//! A stand-in engine for tests: the voice is a gain and a fixed delay, so results are predictable.

use crate::*;

pub struct MockStudio {
    pub block: usize,
    pub latency: usize,
}

impl Default for MockStudio {
    fn default() -> Self {
        Self { block: 1920, latency: 960 }
    }
}

struct MockLive {
    block: usize,
    delay: Vec<f32>,
    at: usize,
    gain: f32,
}

fn gain_of(v: &Voice) -> Result<f32> {
    match (v.data.engine.as_str(), v.data.vectors.first().and_then(|x| x.first())) {
        ("mock", Some(g)) => Ok(*g),
        _ => Err(VoiceError::Unsupported(v.info.name.clone())),
    }
}

impl LiveEngine for MockLive {
    fn block(&self) -> usize {
        self.block
    }
    fn latency(&self) -> usize {
        self.delay.len()
    }
    fn warm_up(&mut self) -> Result<()> {
        Ok(())
    }
    fn set_voice(&mut self, voice: &Arc<Voice>) -> Result<()> {
        self.gain = gain_of(voice)?;
        Ok(())
    }
    fn set_params(&mut self, _: Params) {}
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        for (x, y) in input.iter().zip(output) {
            *y = std::mem::replace(&mut self.delay[self.at], *x) * self.gain;
            self.at = (self.at + 1) % self.delay.len();
        }
    }
    fn reset(&mut self) {
        self.delay.fill(0.0);
    }
}

struct MockFile;

impl FileEngine for MockFile {
    fn convert(
        &mut self,
        audio: &[f32],
        rate: u32,
        voice: &Voice,
        _: Params,
        progress: &mut dyn FnMut(f32) -> ControlFlow<()>,
    ) -> Result<Converted> {
        let gain = gain_of(voice)?;
        let mut out = Vec::with_capacity(audio.len());
        for part in audio.chunks(rate.max(1) as usize) {
            out.extend(part.iter().map(|x| x * gain));
            if progress(out.len() as f32 / audio.len() as f32).is_break() {
                return Err(VoiceError::Cancelled);
            }
        }
        Ok(Converted { audio: out, rate })
    }
}

impl MockStudio {
    pub fn voice(name: &str, gain: f32, median: f32) -> Arc<Voice> {
        Arc::new(Voice {
            info: VoiceInfo {
                id: VoiceId(name.to_lowercase().into()),
                name: name.into(),
                tagline: "Test voice".into(),
                about: "Only for tests.".into(),
                presents: Presents::Between,
                accent: "None".into(),
                kind: Kind::Human,
                pitch: PitchRange { low: median * 0.8, median, high: median * 1.3 },
                traits: Traits::default(),
                provenance: Provenance { source: "mock".into(), license: "none".into(), attribution: String::new(), consent: "synthetic".into() },
            },
            data: VoiceData { engine: "mock".into(), vectors: vec![vec![gain].into()] },
        })
    }
}

impl Studio for MockStudio {
    fn voices(&self) -> Arc<[Arc<Voice>]> {
        (0..12).map(|i| Self::voice(&format!("Mock{i}"), 0.3 + 0.05 * i as f32, 85.0 + 15.0 * i as f32)).collect()
    }
    fn live(&self, _: Quality) -> Result<Box<dyn LiveEngine>> {
        Ok(Box::new(MockLive { block: self.block, delay: vec![0.0; self.latency.max(1)], at: 0, gain: 0.0 }))
    }
    fn live_larger(&self, q: Quality, step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        let larger = Self { block: self.block * (step + 1), latency: self.latency };
        (step <= 2).then(|| larger.live(q)).transpose()
    }
    fn file(&self) -> Result<Box<dyn FileEngine>> {
        Ok(Box::new(MockFile))
    }
    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice> {
        if audio.len() < 5 * rate as usize {
            return Err(VoiceError::Recording("Record at least five seconds.".into()));
        }
        Ok(Voice { info, data: VoiceData { engine: "mock".into(), vectors: vec![vec![0.5].into()] } })
    }
    fn blend(&self, parts: &[(Arc<Voice>, f32)], info: VoiceInfo) -> Result<Voice> {
        let sum: f32 = parts.iter().map(|p| p.1).sum();
        if parts.is_empty() || sum <= 0.0 {
            return Err(VoiceError::Unsupported("nothing to blend".into()));
        }
        let mut gain = 0.0;
        for (v, w) in parts {
            gain += gain_of(v)? * w / sum;
        }
        Ok(Voice { info, data: VoiceData { engine: "mock".into(), vectors: vec![vec![gain].into()] } })
    }
}
