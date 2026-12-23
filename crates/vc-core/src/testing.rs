//! Stand-ins for tests, here and in the user interface: synthetic speech, and a voice engine whose
//! output cannot be mistaken for its input.

use std::{
    collections::VecDeque,
    f64::consts::TAU,
    ops::ControlFlow,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*},
    },
};
use vc_audio::sim::Rng;
use vc_voice::{mock::MockStudio, *};

/// Something like speech at 48 kHz: voiced syllables with moving pitch and vowels, word gaps, a
/// breath of noise. `amp` is about its peak.
pub fn speech(hz: f32, seconds: f32, amp: f32, seed: u64) -> Vec<f32> {
    const VOWELS: [[f32; 3]; 5] = [[730.0, 1090.0, 2440.0], [270.0, 2290.0, 3010.0], [300.0, 870.0, 2240.0], [530.0, 1840.0, 2480.0], [570.0, 840.0, 2410.0]];
    let mut rng = Rng::new(seed);
    let mut out: Vec<f32> = Vec::with_capacity((seconds * 48_000.0) as usize);
    let (mut phase, mut t) = (0.0f64, 0usize);
    while out.len() < (seconds * 48_000.0) as usize {
        let vowel = VOWELS[(rng.uniform() * 5.0) as usize % 5];
        let len = (48_000.0 * (0.14 + 0.12 * rng.uniform())) as usize;
        let gains: Vec<f32> = (1..=40)
            .map(|k| {
                let f = k as f32 * hz;
                let formants: f32 = vowel.iter().map(|c| 1.0 / (1.0 + ((f - c) / 120.0).powi(2))).sum();
                if f < 5000.0 { (0.15 + formants) / (k as f32).sqrt() } else { 0.0 }
            })
            .collect();
        for i in 0..len {
            let u = i as f32 / len as f32;
            // Falls over a phrase, rises and falls within a syllable.
            let line = 1.06 - 0.12 * ((t as f32 / 48_000.0) % 2.0) / 2.0 + 0.03 * (std::f32::consts::PI * u).sin();
            phase = (phase + (hz * line) as f64 / 48_000.0).fract();
            let voice: f32 = gains.iter().take_while(|g| **g > 0.0).enumerate().map(|(k, g)| g * (TAU * (k + 1) as f64 * phase).sin() as f32).sum();
            out.push(0.35 * voice * (std::f32::consts::PI * u).sin().powf(0.6));
            t += 1;
        }
        let gap = if rng.uniform() < 0.25 { 0.18 } else { 0.02 };
        out.resize(out.len() + (48_000.0 * gap) as usize, 0.0);
    }
    out.truncate((seconds * 48_000.0) as usize);
    let g = amp / crate::level::peak(&out).max(1e-6);
    out.iter_mut().for_each(|x| *x = *x * g + 2e-4 * rng.gauss() as f32);
    out
}

/// What a test can do to the engines of a [`ToneStudio`].
#[derive(Default)]
pub struct Knobs {
    /// The next block of the live engine panics, or contains values that are not numbers.
    pub panic: AtomicBool,
    pub not_a_number: AtomicBool,
    /// The live engine converts nothing: it stays silent, as the contract asks after a fault.
    pub mute: AtomicBool,
    /// The live engine cannot change its voice while it speaks, so engines have to be exchanged.
    pub rigid: AtomicBool,
    /// The live engine can take more time while it speaks: 40 ms for every step.
    pub elastic: AtomicBool,
    /// Blocks that the live engine did not have ready in time.
    pub late: AtomicU64,
    /// The live engine computes on threads of its own and says that they are so busy, percent. 0: it does not.
    pub load: AtomicU64,
    /// Loading a live engine fails.
    pub fail: AtomicBool,
    /// Converting a file, or making a voice from a recording, takes as long as this is set.
    pub slow: AtomicBool,
    /// Engines for files that exist now: natural ones, and those that sound as live.
    pub files: [AtomicUsize; 2],
    /// Whether the last conversion was in a hurry.
    pub hurried: AtomicBool,
    /// Samples in each finished conversion, in order.
    pub finished: Mutex<Vec<usize>>,
    /// Conversions and new voices that are being computed now, and the most there ever were at once.
    pub busy: [AtomicUsize; 2],
    /// Which engine converted last, as in `files`, and what it was asked for.
    pub asked: Mutex<Option<(usize, Params)>>,
    /// Computing time of every live block, microseconds.
    pub spin_us: AtomicU64,
    /// Block of the live engine that processed audio last.
    pub block: AtomicUsize,
    /// Live engines built so far, and those that exist now.
    pub built: AtomicUsize,
    pub live: AtomicUsize,
    /// Freeing a live engine takes as long as this is set.
    pub sticky: AtomicBool,
    held: Mutex<bool>,
    released: Condvar,
}

impl Knobs {
    pub fn held(&self) -> bool {
        *self.held.lock().unwrap()
    }
    /// Loading waits while held.
    pub fn hold(&self, on: bool) {
        *self.held.lock().unwrap() = on;
        self.released.notify_all();
    }
    /// Counts for as long as the result lives.
    fn work(self: &Arc<Self>) -> Busy {
        self.busy[1].fetch_max(self.busy[0].fetch_add(1, Relaxed) + 1, Relaxed);
        Busy(self.clone())
    }
    fn wait(&self) {
        drop(self.released.wait_while(self.held.lock().unwrap(), |held| *held));
    }
}

struct Busy(Arc<Knobs>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy[0].fetch_sub(1, Relaxed);
    }
}

/// Voices that turn speech into a tone with the same loudness curve. Every voice has its own
/// frequency, so a test can tell which voice is heard, and that the microphone is not.
pub struct ToneStudio {
    pub knobs: Arc<Knobs>,
    pub block: usize,
    pub latency: usize,
}

impl Default for ToneStudio {
    fn default() -> Self {
        Self { knobs: Arc::default(), block: 1920, latency: 960 }
    }
}

impl ToneStudio {
    /// Frequency of the library voice number `i`.
    pub fn tone(i: usize) -> f64 {
        600.0 + 100.0 * i as f64
    }
}

fn tone(v: &Voice) -> Option<f64> {
    v.data.vectors.first().filter(|_| v.data.engine == "tone")?.first().map(|hz| *hz as f64)
}
fn tone_of(v: &Voice) -> Result<f64> {
    tone(v).ok_or_else(|| VoiceError::Unsupported(v.info.name.clone()))
}

struct Tone {
    knobs: Arc<Knobs>,
    /// It speaks live and is counted.
    live: bool,
    block: usize,
    /// Latency without the steps.
    usual: usize,
    delay: VecDeque<f32>,
    last: f32,
    envelope: f32,
    phase: f64,
    hz: f64,
}

impl Tone {
    fn step(&mut self, x: f32) -> f32 {
        self.envelope += (x.abs() - self.envelope) * 0.002;
        self.phase = (self.phase + self.hz / 48_000.0).fract();
        let y = self.envelope * (TAU * self.phase).sin() as f32;
        self.delay.push_back(y);
        self.last = self.delay.pop_front().unwrap_or(0.0);
        self.last
    }

    fn new(knobs: Arc<Knobs>, block: usize, latency: usize) -> Self {
        let mut delay = VecDeque::with_capacity(latency + 2 * STEP + 1);
        delay.resize(latency, 0.0);
        Self { knobs, live: false, block, usual: latency, delay, last: 0.0, envelope: 0.0, phase: 0.0, hz: 0.0 }
    }
}

impl Drop for Tone {
    fn drop(&mut self) {
        if self.live {
            while self.knobs.sticky.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            self.knobs.live.fetch_sub(1, Relaxed);
        }
    }
}

/// What a step of an elastic engine adds, samples, and the length of its ramps.
const STEP: usize = 1920;
const RAMP: usize = 240;

impl LiveEngine for Tone {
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
        self.hz = tone_of(voice)?;
        Ok(())
    }
    /// The sound that is under way keeps the old voice.
    fn change_voice(&mut self, voice: &Arc<Voice>) -> Option<usize> {
        self.hz = tone(voice).filter(|_| !self.knobs.rigid.load(Relaxed))?;
        Some(self.delay.len())
    }
    fn change_step(&mut self, step: usize) -> bool {
        if step > 2 || !self.knobs.elastic.load(Relaxed) {
            return false;
        }
        let (now, then) = (self.delay.len(), self.usual + step * STEP);
        (now..then).for_each(|_| self.delay.push_front(0.0));
        self.delay.drain(..now.saturating_sub(then));
        let (more, share) = (then.saturating_sub(now), |i: usize| i as f32 / RAMP as f32);
        if now != then {
            (0..RAMP).for_each(|i| self.delay[more + i] *= share(i));
            (0..RAMP).for_each(|i| self.delay[i] += self.last * (1.0 - share(i)));
        }
        true
    }
    fn misses(&self) -> u64 {
        self.knobs.late.load(Relaxed)
    }
    fn load(&self) -> Option<f32> {
        Some(self.knobs.load.load(Relaxed) as f32 / 100.0).filter(|l| *l > 0.0)
    }
    fn set_params(&mut self, _: Params) {}
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        self.knobs.block.store(self.block, Relaxed);
        let started = std::time::Instant::now();
        while (started.elapsed().as_micros() as u64) < self.knobs.spin_us.load(Relaxed) {
            std::hint::spin_loop();
        }
        assert!(!self.knobs.panic.swap(false, Relaxed), "the test asked for this panic");
        for (x, y) in input.iter().zip(output.iter_mut()) {
            *y = self.step(*x);
        }
        if self.knobs.not_a_number.swap(false, Relaxed) {
            output[self.block / 2] = f32::NAN;
        }
        if self.knobs.mute.load(Relaxed) {
            output.fill(0.0);
        }
    }
    fn reset(&mut self) {
        self.delay.iter_mut().for_each(|y| *y = 0.0);
        (self.envelope, self.last) = (0.0, 0.0);
    }
}

/// The same for recordings. `kind` is its place in [`Knobs::files`].
struct Filing {
    tone: Tone,
    knobs: Arc<Knobs>,
    kind: usize,
}

impl Drop for Filing {
    fn drop(&mut self) {
        self.knobs.files[self.kind].fetch_sub(1, Relaxed);
    }
}

impl FileEngine for Filing {
    fn hurry(&mut self, on: bool) {
        self.knobs.hurried.store(on, Relaxed);
    }
    fn convert(&mut self, audio: &[f32], rate: u32, voice: &Voice, params: Params, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Converted> {
        *self.knobs.asked.lock().unwrap() = Some((self.kind, params));
        let _busy = self.knobs.work();
        let done = self.tone.convert(audio, rate, voice, progress)?;
        self.knobs.finished.lock().unwrap().push(audio.len());
        Ok(done)
    }
}

impl Tone {
    fn convert(&mut self, audio: &[f32], rate: u32, voice: &Voice, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Converted> {
        self.hz = tone_of(voice)?;
        let mut out = Vec::with_capacity(audio.len());
        for part in audio.chunks(rate.max(1) as usize) {
            while self.knobs.slow.load(Relaxed) && progress(0.0).is_continue() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            out.extend(part.iter().map(|x| self.step(*x)));
            if progress(out.len() as f32 / audio.len() as f32).is_break() {
                return Err(VoiceError::Cancelled);
            }
        }
        Ok(Converted { audio: out, rate })
    }
}

impl ToneStudio {
    fn filing(&self, kind: usize) -> Box<Filing> {
        self.knobs.files[kind].fetch_add(1, Relaxed);
        let tone = Tone::new(self.knobs.clone(), 0, 0);
        Box::new(Filing { tone, knobs: self.knobs.clone(), kind })
    }
}

impl Studio for ToneStudio {
    fn voices(&self) -> Arc<[Arc<Voice>]> {
        let tone = |(i, v): (usize, &Arc<Voice>)| {
            let data = VoiceData { engine: "tone".into(), vectors: vec![vec![Self::tone(i) as f32].into()] };
            Arc::new(Voice { info: v.info.clone(), data })
        };
        MockStudio::default().voices().iter().enumerate().map(tone).collect()
    }
    fn live(&self, q: Quality) -> Result<Box<dyn LiveEngine>> {
        Ok(self.live_larger(q, 0)?.expect("step 0 always exists"))
    }
    fn live_larger(&self, _: Quality, step: usize) -> Result<Option<Box<dyn LiveEngine>>> {
        self.knobs.wait();
        if self.knobs.fail.load(Relaxed) {
            return Err(VoiceError::Model("test.onnx".into()));
        }
        if step > 2 {
            return Ok(None);
        }
        self.knobs.built.fetch_add(1, Relaxed);
        self.knobs.live.fetch_add(1, Relaxed);
        let elastic = self.knobs.elastic.load(Relaxed);
        let mut e = Tone::new(self.knobs.clone(), if elastic { self.block } else { self.block * (step + 1) }, self.latency);
        e.live = true;
        if elastic {
            e.change_step(step);
        }
        Ok(Some(Box::new(e)))
    }
    fn file(&self) -> Result<Box<dyn FileEngine>> {
        Ok(self.filing(0))
    }
    fn file_as_live(&self) -> Result<Box<dyn FileEngine>> {
        Ok(self.filing(1))
    }
    fn clone_voice(&self, audio: &[f32], rate: u32, info: VoiceInfo) -> Result<Voice> {
        MockStudio::default().clone_voice(audio, rate, info).map(|v| Voice { data: VoiceData { engine: "tone".into(), vectors: vec![vec![2500.0].into()] }, ..v })
    }
    fn clone_voice_while(&self, audio: &[f32], rate: u32, info: VoiceInfo, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Voice> {
        let _busy = self.knobs.work();
        for done in [0.25, 0.5] {
            if progress(done).is_break() {
                return Err(VoiceError::Cancelled);
            }
            while self.knobs.slow.load(Relaxed) && progress(done).is_continue() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        self.clone_voice(audio, rate, info)
    }
    fn blend(&self, parts: &[(Arc<Voice>, f32)], info: VoiceInfo) -> Result<Voice> {
        let sum: f32 = parts.iter().map(|p| p.1).sum();
        let mut hz = 0.0;
        for (v, w) in parts {
            hz += tone_of(v)? as f32 * w / sum;
        }
        Ok(Voice { info, data: VoiceData { engine: "tone".into(), vectors: vec![vec![hz].into()] } })
    }
}
