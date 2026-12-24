use super::{path::*, *};
use crate::{
    chain::{self, Cleanup},
    testing::{ToneStudio, speech},
};
use std::sync::Arc;
use vc_voice::{LiveEngine, Params, Quality, Studio, Voice, mock::MockStudio};

const SPEC: Spec = Spec { quality: Quality::Balanced, step: 0, round: 0 };

fn path(studio: &dyn Studio, voice: &Arc<Voice>, health: &Arc<EngineHealth>) -> Box<Path> {
    let mut e = studio.live(SPEC.quality).unwrap();
    e.set_voice(voice).unwrap();
    Box::new(Path::new(e, SPEC, voice.clone(), HOP, health.clone()))
}

fn colour() -> Box<Fx<Colour>> {
    Box::new(Fx(Colour::new(Default::default(), None, HOP)))
}

struct Rig {
    graph: Graph,
    link: Link,
    health: Arc<EngineHealth>,
    others: Vec<f32>,
    me: Vec<f32>,
}

impl Rig {
    fn new() -> Self {
        let (graph, link) = Graph::new(chain::clean(Cleanup::Off, 0.0, HOP), Arc::default());
        Self { graph, link, health: Arc::default(), others: Vec::new(), me: Vec::new() }
    }
    fn send(&self, m: ToGraph) {
        self.link.to.try_send(m).ok().unwrap();
    }
    /// Returns the flag that says whether this engine has failed.
    fn voice(&self, studio: &dyn Studio, i: usize) -> Arc<AtomicBool> {
        let path = path(studio, &studio.voices()[i], &self.health);
        let failed = path.failed.clone();
        self.send(ToGraph::Voice { path, colour: colour(), overlap: true });
        failed
    }
    fn feed(&mut self, x: &[f32]) {
        let (mut a, mut b) = ([0.0; HOP], [0.0; HOP]);
        for h in x.as_chunks::<HOP>().0 {
            a.fill(0.0);
            self.graph.process(h, &mut a);
            assert!(self.graph.monitor(&mut b));
            self.others.extend(a);
            self.me.extend(b);
        }
    }
    fn clear(&mut self) {
        self.others.clear();
        self.me.clear();
    }
}

/// Share of `hz` in a stretch of audio: 1 for that sine alone.
fn share(x: &[f32], hz: f64) -> f64 {
    let (mut re, mut im, mut all) = (0.0, 0.0, 1e-12);
    for (i, v) in x.iter().enumerate() {
        let (s, c) = (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin_cos();
        (re, im, all) = (re + c * *v as f64, im + s * *v as f64, all + (*v as f64).powi(2));
    }
    2.0 * (re * re + im * im) / x.len() as f64 / all
}

/// The engine's own latency, its block and the hop add up to what is reported, for sizes that fit
/// the hop and sizes that do not.
#[test]
fn reported_latency_is_true() {
    for (block, latency) in [(1920, 960), (480, 1), (2048, 700), (333, 64), (4800, 100)] {
        let studio = MockStudio { block, latency };
        let mut r = Rig::new();
        r.voice(&studio, 6);
        r.feed(&vec![0.0; 48_000]);
        r.clear();
        let mut x = vec![0.0; 24_000];
        x[1234] = 0.1;
        r.feed(&x);
        let at = r.others.iter().position(|v| *v != 0.0).unwrap();
        let said = r.link.meters.latency.load(Relaxed) as usize;
        assert_eq!(at - 1234, said, "block {block}");
        // The tapes are cut before the limiter, and in step with each other.
        for tape in [&r.link.tapes.original, &r.link.tapes.voice] {
            let mut x = vec![0.0; 24_000];
            tape.read(tape.end() - 24_000, &mut x);
            assert_eq!(x.iter().position(|v| *v != 0.0), Some(at - Limiter::new().latency()));
        }
    }
}

/// Gives back what it hears, 190 ms later, and is told what its pitch network says.
struct Echo(std::collections::VecDeque<f32>, [f32; 14]);

impl LiveEngine for Echo {
    fn block(&self) -> usize {
        HOP
    }
    fn latency(&self) -> usize {
        self.0.len()
    }
    fn warm_up(&mut self) -> vc_voice::Result<()> {
        Ok(())
    }
    fn set_voice(&mut self, _: &Arc<Voice>) -> vc_voice::Result<()> {
        Ok(())
    }
    fn set_params(&mut self, _: Params) {}
    fn process(&mut self, x: &[f32], y: &mut [f32]) {
        self.0.extend(x);
        y.iter_mut().for_each(|y| *y = self.0.pop_front().unwrap());
    }
    fn reset(&mut self) {
        self.0.iter_mut().for_each(|y| *y = 0.0);
    }
    fn pitched(&self) -> Option<(&[f32], usize)> {
        Some((&self.1, 6))
    }
}

/// Whatever an engine makes of clicks, others hear it only when somebody speaks, and the user's own voice stays as it is.
#[test]
fn an_engine_is_heard_only_while_somebody_speaks() {
    let clicks: Vec<f32> = (0..96_000).map(|i| if i % 9_600 < 40 { 0.3 } else { 0.0 }).collect();
    let loud = |x: &[f32]| x.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let rig = |pitch: f32| {
        let r = Rig::new();
        let echo = Box::new(Echo(vec![0.0; 19 * HOP].into(), [pitch; 14]));
        let path = Box::new(Path::new(echo, SPEC, MockStudio::default().voices()[6].clone(), HOP, r.health.clone()));
        r.send(ToGraph::Voice { path, colour: colour(), overlap: true });
        r
    };
    let mut r = rig(0.0);
    r.feed(&clicks);
    assert_eq!(loud(&r.others), 0.0);
    r.link.controls.as_me.store(true, Relaxed);
    r.feed(&clicks);
    assert!(loud(&r.others) > 0.05, "as oneself: {}", loud(&r.others));
    let mut r = rig(0.9);
    r.feed(&speech(140.0, 4.0, 0.3, 1));
    assert!(loud(&r.others) > 0.1, "spoken: {}", loud(&r.others));
}

/// "Speak as me" switches between two signals that are in step, so nothing is lost or doubled.
#[test]
fn speaking_as_me_is_aligned_and_smooth() {
    let mut r = Rig::new();
    r.voice(&MockStudio::default(), 6);
    let x = speech(140.0, 6.0, 0.3, 1);
    r.feed(&x[..96_000]);
    r.link.controls.as_me.store(true, Relaxed);
    r.feed(&x[96_000..192_000]);
    r.link.controls.as_me.store(false, Relaxed);
    r.feed(&x[192_000..]);
    let late = r.link.meters.latency.load(Relaxed) as usize;
    // In short pieces, because the loudness is corrected slowly all the time, and only the treble,
    // because the high-pass turns the phase of the bass.
    let sharp = |x: &[f32]| x.windows(3).map(|w| w[0] - 2.0 * w[1] + w[2]).collect::<Vec<_>>();
    let (x, others) = (sharp(&x), sharp(&r.others));
    let same = |range: std::ops::Range<usize>| {
        let pieces = range.step_by(960).map(|a| {
            let (mut xy, mut xx, mut yy) = (0.0, 1e-9, 1e-9);
            for i in a..a + 960 {
                let (x, y) = (x[i - late], others[i]);
                (xy, xx, yy) = (xy + x * y, xx + x * x, yy + y * y);
            }
            if xx < 1e-4 { 1.0 } else { xy / (xx * yy).sqrt() }
        });
        pieces.fold(1.0, f32::min)
    };
    let (voice, own, back) = (same(20_000..90_000), same(90_000..190_000), same(190_000..280_000));
    // One sample of difference would already give 0.97.
    assert!(voice > 0.99 && own > 0.99 && back > 0.99, "the same wave all the time: {voice} {own} {back}");
}

/// After a panic or invalid numbers the engine is not called again: silence without a click, until
/// there is another one.
#[test]
fn engine_faults_are_silent_and_smooth() {
    let studio = ToneStudio::default();
    let mut r = Rig::new();
    let mut failed = r.voice(&studio, 3);
    let hum: Vec<f32> = (0..48_000).map(|i| 0.3 * (i as f32 * 0.02).sin()).collect();
    r.feed(&hum);
    let steepest = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    let honest = steepest(&r.others[20_000..]);

    for knob in [&studio.knobs.not_a_number, &studio.knobs.panic] {
        r.clear();
        assert!(!failed.load(Relaxed));
        knob.store(true, Relaxed);
        r.feed(&hum);
        r.feed(&hum);
        assert!(failed.load(Relaxed));
        assert!(r.others.iter().all(|v| v.is_finite()) && steepest(&r.others) < 1.3 * honest);
        assert!(r.others[10_000..].iter().all(|v| *v == 0.0), "silent, not the microphone");
        failed = r.voice(&studio, 3);
        r.feed(&hum);
    }

    // A new engine takes over.
    r.clear();
    r.voice(&studio, 5);
    r.feed(&hum);
    assert!(share(&r.others[20_000..], ToneStudio::tone(5)) > 0.99);
}

/// A new voice in the running engine arrives without a gap, and its colour at the same moment, for engines of every
/// block. One that the engine refuses comes back, and nothing changes.
#[test]
fn a_change_of_voice_and_its_colour_arrive_together() {
    for (block, latency) in [(480, 960), (1920, 960), (2048, 700)] {
        let studio = ToneStudio { block, latency, ..Default::default() };
        let mut r = Rig::new();
        r.voice(&studio, 3);
        let hum = |n: usize| (0..HOP * n).map(|i| 0.3 * (i as f32 * 0.02).sin()).collect::<Vec<_>>();
        r.feed(&hum(100));
        r.link.from.try_iter().for_each(drop);
        r.clear();
        let (old, new) = (studio.voices()[3].clone(), studio.voices()[8].clone());
        // The new voice is much darker. Its colour must not touch the old one.
        let dark = || Box::new(Fx(Colour::new(chain::Shape { brightness: -1.0, ..Default::default() }, None, HOP)));
        r.send(ToGraph::Change { voice: new.clone(), params: Default::default(), colour: Some(dark()) });
        r.feed(&hum(100));
        let level = |x: &[f32], i: usize| x.as_chunks::<480>().0.iter().map(|c| share(c, ToneStudio::tone(i)) * crate::level::rms(c) as f64).collect::<Vec<_>>();
        let (before, after) = (level(&r.others, 3), level(&r.others, 8));
        let turn = (0..100).find(|i| after[*i] > before[*i]).unwrap();
        let late = r.link.meters.latency.load(Relaxed) as usize / HOP;
        assert!(turn <= late + 1, "block {block}: heard after {turn}0 ms, the delay is {late}0 ms");
        assert!(before[..turn - 1].iter().all(|l| (l / before[0] - 1.0).abs() < 0.05), "block {block}: {before:?}");
        assert!(r.others.as_chunks::<480>().0.iter().all(|c| crate::level::rms(c) > 0.3 * crate::level::rms(&r.others[..4800])), "block {block}: a gap");
        let given: Vec<_> = r.link.from.try_iter().collect();
        assert!(given.iter().any(|m| matches!(m, FromGraph::Changed(v, true) if v.info.id == old.info.id)));
        assert!(given.iter().any(|m| matches!(m, FromGraph::Colour(_))));

        // Another engine's voice.
        r.clear();
        let mut stranger = (*old).clone();
        stranger.data.engine = "another".into();
        r.send(ToGraph::Change { voice: Arc::new(stranger), params: Default::default(), colour: Some(colour()) });
        r.feed(&hum(100));
        let given: Vec<_> = r.link.from.try_iter().collect();
        assert!(matches!(&given[..], [FromGraph::Changed(v, false), FromGraph::Colour(_)] if v.data.engine == "another"));
        assert!(share(&r.others[4800..], ToneStudio::tone(8)) > 0.99);
    }
}

/// Mute is for others: the user can still try the voice. Sounds stay audible and push it back.
#[test]
fn buses_are_separate() {
    let mut r = Rig::new();
    r.voice(&ToneStudio::default(), 0);
    let c = &r.link.controls;
    c.hear.store(true, Relaxed);
    c.set_volumes(0.5, 0.25, 0.5);
    let x = speech(140.0, 3.0, 0.4, 1);
    (0..5).for_each(|_| r.feed(&x));
    r.clear();
    r.feed(&x);
    let loud = crate::level::rms(&r.others[100_000..]);
    assert_eq!(r.others[100_000..], r.me[100_000..]);

    r.clear();
    r.link.controls.muted.store(true, Relaxed);
    r.feed(&x);
    assert!(r.others[4800..].iter().all(|v| *v == 0.0));
    assert!((crate::level::rms(&r.me[100_000..]) / loud - 1.0).abs() < 0.05);

    r.clear();
    r.send(ToGraph::Play(Shot { pad: 1, audio: vec![0.4; 144_000].into(), gain: 1.0, looped: false }));
    r.feed(&vec![0.0; 144_000]);
    assert!((r.others[90_000] - 0.2).abs() < 1e-6 && (r.me[90_000] - 0.1).abs() < 1e-3);
    r.link.controls.muted.store(false, Relaxed);
    r.send(ToGraph::Play(Shot { pad: 2, audio: vec![1e-9; 144_000].into(), gain: 1.0, looped: false }));
    r.clear();
    r.feed(&x);
    assert!((crate::level::rms(&r.others[100_000..]) / loud - 0.5).abs() < 0.05, "ducked by half");
    assert!(r.link.from.try_iter().any(|m| matches!(m, FromGraph::Shot(s) if s.pad == 1)), "audio comes back to be freed");
}

/// The comparison plays the original as loud as the voice, and only to the user.
#[test]
fn comparing_is_private_and_equally_loud() {
    let mut r = Rig::new();
    r.voice(&MockStudio::default(), 0);
    r.link.controls.hear.store(true, Relaxed);
    let x = speech(140.0, 6.0, 0.4, 1);
    // Until the loudness has settled.
    (0..3).for_each(|_| r.feed(&x));
    r.clear();
    r.feed(&x);
    let voice = vc_dsp::level::loudness(&r.me[96_000..]).unwrap();
    r.clear();
    r.link.controls.compare.store(true, Relaxed);
    r.feed(&x);
    let original = vc_dsp::level::loudness(&r.me[96_000..]).unwrap();
    assert!((voice - original).abs() < 0.5, "{voice} against {original} LUFS");
    assert!((vc_dsp::level::loudness(&r.others[96_000..]).unwrap() - voice).abs() < 0.1);
}

/// A loop through a room that rings at 1200 Hz: what the user hears comes back into the microphone,
/// there a little louder each time.
#[test]
fn feedback_is_cut_off() {
    let mut r = Rig::new();
    r.voice(&MockStudio { block: 480, latency: 480 }, 11);
    r.link.controls.hear.store(true, Relaxed);
    let said = speech(140.0, 1.0, 0.02, 1);
    let mut cut = None;
    let (w, r2) = (std::f32::consts::TAU * 1200.0 / 48_000.0, 0.98f32);
    let (mut y1, mut y2) = (0.0, 0.0);
    for hop in 0..600 {
        let x: Vec<f32> = (0..HOP)
            .map(|i| {
                let t = hop * HOP + i;
                // 20 ms through the air and the converters.
                let back = t.checked_sub(960).and_then(|k| r.me.get(k)).copied().unwrap_or(0.0);
                let y0 = (1.0 - r2) * w.sin() * 2.0 * back + 2.0 * r2 * w.cos() * y1 - r2 * r2 * y2;
                (y1, y2) = (y0, y1);
                (said.get(t).copied().unwrap_or(0.0) + 1.6 * y0).clamp(-1.0, 1.0)
            })
            .collect();
        r.feed(&x);
        if r.link.from.try_iter().any(|m| matches!(m, FromGraph::Howl)) {
            cut.get_or_insert(hop);
        }
    }
    let hop = cut.expect("noticed");
    assert!(hop < 60, "noticed after {} s", hop as f32 / 100.0);
    assert!(r.me[(hop + 3) * HOP..].iter().all(|v| *v == 0.0), "silent within 30 ms");
}

/// Stopping while "speak as me" is on and starting without it must not begin with the real voice.
#[test]
fn a_restart_forgets_speaking_as_me() {
    // Hardly any delay: a longer one would hide the beginning.
    let studio = ToneStudio { block: 480, latency: 1, ..Default::default() };
    let mut r = Rig::new();
    r.voice(&studio, 2);
    r.link.controls.as_me.store(true, Relaxed);
    let tone: Vec<f32> = (0..48_000).map(|i| 0.5 * (std::f32::consts::TAU * 3137.0 * i as f32 / 48_000.0).sin()).collect();
    r.feed(&tone);
    assert!(share(&r.others[24_000..], 3137.0) > 0.99, "it does work");
    r.link.controls.as_me.store(false, Relaxed);
    r.graph.reset();
    r.clear();
    r.feed(&tone);
    let worst = r.others.chunks(960).map(|c| share(c, 3137.0) * crate::level::rms(c) as f64).fold(0.0, f64::max);
    assert!(worst < 1e-4, "{worst}");
}
