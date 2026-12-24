//! The live graph, run by `vc-audio` on its worker thread.
//!
//! ```text
//!  mic -+- clean -+- voice engine - colour -+- level -+--------- mute - duck -+- limit -> others
//!       |         '- same delay - "as me" --'         |                       |
//!       '- same delay (original) - "compare" ---------'- hear myself - duck -+|- limit -> me
//!                                                         soundboard --------''
//! ```
//!
//! The original voice can reach `others` only through "as me". An engine that is missing, late or
//! broken is silence. Nothing here allocates, locks or frees: whatever is replaced travels back to
//! the control thread.

pub mod board;
pub mod path;
pub mod slot;

use crate::chain::{Colour, Shape};
use board::{Mixer, Shot};
use path::{EngineHealth, Path};
use slot::{Slot, Stage, smooth};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU32, Ordering::*},
    mpsc::{Receiver, SyncSender, sync_channel},
};
use vc_audio::{
    Processor,
    ring::{RingReader, RingWriter, ring},
};
use vc_dsp::{
    Block,
    clean::Clean,
    level::{DeEsser, Howl, LIVE_LUFS, Limiter, Rider},
    meter::{Features, Meter, MeterReader},
};
use vc_voice::{Params, Voice};

/// 10 ms. Engines with larger blocks run every few hops; that costs no extra delay.
pub const HOP: usize = 480;

/// In-place processing that can be exchanged.
pub struct Fx<B>(pub B);

impl<B: Block> Stage for Fx<B> {
    fn run(&mut self, x: &[f32], y: &mut [f32]) {
        y.copy_from_slice(x);
        self.0.process(y);
    }
    fn latency(&self) -> usize {
        self.0.latency()
    }
    fn reset(&mut self) {
        self.0.reset();
    }
}

pub enum ToGraph {
    /// A voice comes with its colour. `overlap`: the computer can run the old and the new engine
    /// together for a moment.
    Voice { path: Box<Path>, colour: Box<Fx<Colour>>, overlap: bool },
    /// Another voice in the engine that is there, heard within its delay. The colour changes at the same moment; `None`
    /// if both voices have the same. Not while engines are exchanged.
    Change { voice: Arc<Voice>, params: Params, colour: Option<Box<Fx<Colour>>> },
    /// More or less time for the engine that is there, see [`vc_voice::LiveEngine::change_step`].
    Step(usize),
    Clean(Box<Fx<Clean>>),
    Colour(Box<Fx<Colour>>),
    /// Sliders and amount of the character for the colour that is already there.
    Adjust(Shape, f32),
    Params(Params),
    Play(Shot),
    Stop(Option<u32>),
}

/// Things given back, to be reused or freed, and news. Send the next exchange of a kind only after
/// the old part has come back: replacing one that is fading in would click.
pub enum FromGraph {
    Path(Box<Path>),
    /// The answer to every [`ToGraph::Change`]: the voice before, or the new one if the engine could not take it.
    Changed(Arc<Voice>, bool),
    /// The answer to every [`ToGraph::Step`]. False: that step needs another engine.
    Stepped(usize, bool),
    Clean(Box<Fx<Clean>>),
    Colour(Box<Fx<Colour>>),
    Shot(Shot),
    Howl,
    /// The answer to [`Controls::rest`]: every engine that was here.
    Rested([Option<Box<Path>>; 2]),
}

/// Switches and volumes. Changes are smoothed by the graph.
#[derive(Default)]
pub struct Controls {
    pub muted: AtomicBool,
    pub as_me: AtomicBool,
    pub compare: AtomicBool,
    pub hear: AtomicBool,
    /// Nobody needs the voice: the graph gives it back, but only while no sound flows. Take the wish back before the input opens.
    pub rest: AtomicBool,
    others: AtomicU32,
    me: AtomicU32,
    duck: AtomicU32,
}

impl Controls {
    /// Gains of the soundboard for others and for the user, and of the voice while a sound plays.
    pub fn set_volumes(&self, others: f32, me: f32, duck: f32) {
        self.others.store(others.to_bits(), Relaxed);
        self.me.store(me.to_bits(), Relaxed);
        self.duck.store(duck.to_bits(), Relaxed);
    }
}

/// Numbers that move all the time. Read them for every frame that is drawn.
pub struct Meters {
    /// The microphone, and what others hear. A new graph brings new ones; the audio never waits here.
    readers: Mutex<[MeterReader; 2]>,
    pub(crate) latency: AtomicU32,
    pub(crate) position: AtomicU32,
    /// What the automatic level adds to the microphone, dB.
    pub(crate) gain: AtomicU32,
    pub(crate) health: Arc<EngineHealth>,
}

impl Default for Meters {
    fn default() -> Self {
        let silent = Meter::new().reader();
        Self { readers: Mutex::new([silent.clone(), silent]), latency: AtomicU32::new(0), position: AtomicU32::new(0), gain: AtomicU32::new(0), health: Arc::default() }
    }
}

impl Meters {
    fn readers(&self) -> MutexGuard<'_, [MeterReader; 2]> {
        self.readers.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Level, spectrum, pitch and syllables of the microphone.
    pub fn mic(&self) -> Features {
        self.readers()[0].read()
    }
    /// The same of what others hear.
    pub fn others(&self) -> Features {
        self.readers()[1].read()
    }
    /// Blocks of the voice that were not ready in time since the app started. Each was silence.
    pub fn misses(&self) -> u64 {
        self.health.misses()
    }
    /// Where the player is in the take, 0..1.
    pub fn position(&self) -> f32 {
        f32::from_bits(self.position.load(Relaxed))
    }
}

/// The last 43 seconds of three tracks, sample by sample in step.
#[derive(Clone)]
pub struct Tapes {
    /// The microphone, delayed so that it matches the voice.
    pub original: RingReader,
    /// The voice, before mute.
    pub voice: RingReader,
    /// The soundboard as others hear it.
    pub sounds: RingReader,
}

const TAPE: usize = 1 << 21;

/// What the control thread keeps of a graph.
pub struct Link {
    pub to: SyncSender<ToGraph>,
    pub from: Receiver<FromGraph>,
    pub controls: Arc<Controls>,
    pub meters: Arc<Meters>,
    pub tapes: Tapes,
}

/// Moves to its target in a straight line.
struct Glide {
    now: f32,
    step: f32,
}

impl Glide {
    fn new(now: f32, seconds: f32) -> Self {
        Self { now, step: 1.0 / (48_000.0 * seconds) }
    }
    fn to(&mut self, target: f32) -> f32 {
        self.now += (target - self.now).clamp(-self.step, self.step);
        self.now
    }
}

/// A delay whose length may change: the old and the new position are crossfaded.
struct Line {
    buf: Vec<f32>,
    at: usize,
    lag: usize,
    before: usize,
    fade: Glide,
}

impl Line {
    fn new() -> Self {
        // 2.7 s: more than any live engine may need.
        Self { buf: vec![0.0; 1 << 17], at: 0, lag: 0, before: 0, fade: Glide::new(1.0, 0.04) }
    }
    fn run(&mut self, x: &[f32], lag: usize, y: &mut [f32]) {
        if lag != self.lag && self.fade.now == 1.0 {
            (self.before, self.lag) = (self.lag, lag.min(self.buf.len() - x.len()));
            self.fade.now = 0.0;
        }
        let mask = self.buf.len() - 1;
        for (x, y) in x.iter().zip(y) {
            self.buf[self.at & mask] = *x;
            let old = |lag: usize| self.buf[self.at.wrapping_sub(lag) & mask];
            let t = smooth(self.fade.to(1.0));
            *y = if t == 1.0 { old(self.lag) } else { old(self.before) * (1.0 - t) + old(self.lag) * t };
            self.at = self.at.wrapping_add(1);
        }
    }
    fn reset(&mut self) {
        self.buf.fill(0.0);
    }
}

pub struct Graph {
    from: Receiver<ToGraph>,
    to: SyncSender<FromGraph>,
    controls: Arc<Controls>,
    meters: Arc<Meters>,
    look: [Meter; 2],
    tapes: [RingWriter; 3],

    clean: Slot<Fx<Clean>>,
    voice: Slot<Path>,
    colour: Slot<Fx<Colour>>,
    de_esser: DeEsser,
    rider: Rider,
    limiters: [Limiter; 2],
    own: Line,
    original: Line,
    board: Mixer,
    howl: Howl,
    /// Feedback was heard; silent until "hear myself" is switched off and on.
    cut: bool,
    /// Nothing has been processed since the input started: changes need no crossfade.
    fresh: bool,

    as_me: Glide,
    compare: Glide,
    hear: Glide,
    open: Glide,
    duck: Glide,
    volumes: [Glide; 2],
    /// Energy of the voice and of the original over the last second or so, for equal loudness.
    energy: [f32; 2],
    level: Glide,

    /// Clean, converted, coloured, own voice, original, sounds, and what the user hears.
    a: [Vec<f32>; 7],
}

impl Graph {
    pub fn new(clean: Clean, meters: Arc<Meters>) -> (Self, Link) {
        let (to_graph, from_control) = sync_channel(256);
        let (to_control, from_graph) = sync_channel(256);
        let controls = Arc::new(Controls::default());
        controls.set_volumes(1.0, 1.0, 1.0);
        let [(o, original), (v, voice), (s, sounds)] = [(); 3].map(|_| ring(TAPE));
        let (mut clean_slot, mut colour_slot) = (Slot::new(HOP), Slot::new(HOP));
        clean_slot.put(Box::new(Fx(clean)), 0, true, true);
        colour_slot.put(Box::new(Fx(Colour::new(Default::default(), None, HOP))), 0, true, true);
        let look = [Meter::new(), Meter::new()];
        *meters.readers() = [look[0].reader(), look[1].reader()];
        let graph = Self {
            from: from_control, to: to_control, controls: controls.clone(), meters: meters.clone(), look, tapes: [o, v, s],
            clean: clean_slot, voice: Slot::new(HOP), colour: colour_slot, de_esser: DeEsser::new(), rider: Rider::new(LIVE_LUFS),
            limiters: [Limiter::new(), Limiter::new()], own: Line::new(), original: Line::new(),
            board: Mixer::default(), howl: Howl::default(), cut: false, fresh: true,
            as_me: Glide::new(0.0, 0.03), compare: Glide::new(0.0, 0.03), hear: Glide::new(0.0, 0.015), open: Glide::new(1.0, 0.015),
            duck: Glide::new(1.0, 0.15), volumes: [Glide::new(1.0, 0.05), Glide::new(1.0, 0.05)],
            energy: [0.0; 2], level: Glide::new(1.0, 0.5), a: [(); 7].map(|_| vec![0.0; HOP]),
        };
        (graph, Link { to: to_graph, from: from_graph, controls, meters, tapes: Tapes { original, voice, sounds } })
    }

    fn receive(&mut self) {
        while let Ok(m) = self.from.try_recv() {
            match m {
                ToGraph::Voice { path, colour, overlap } => {
                    // The new colour waits for the new voice.
                    let old = self.colour.put(colour, path.latency(), overlap, self.fresh);
                    old.into_iter().flatten().for_each(|f| give(&self.to, FromGraph::Colour(f)));
                    let old = self.voice.put(path, 0, overlap, self.fresh);
                    old.into_iter().flatten().for_each(|p| give(&self.to, FromGraph::Path(p)));
                }
                ToGraph::Change { voice, params, colour } => {
                    let (back, lag) = match self.voice.now_mut() {
                        Some(p) => p.change(voice, params),
                        None => (voice, None),
                    };
                    give(&self.to, FromGraph::Changed(back, lag.is_some()));
                    let unused = match (colour, lag) {
                        (Some(c), Some(lag)) => self.colour.put(c, lag, true, self.fresh),
                        (c, _) => [c, None],
                    };
                    unused.into_iter().flatten().for_each(|f| give(&self.to, FromGraph::Colour(f)));
                }
                ToGraph::Step(step) => {
                    let done = self.voice.now_mut().is_some_and(|p| p.change_step(step));
                    give(&self.to, FromGraph::Stepped(step, done));
                }
                ToGraph::Clean(fx) => {
                    let old = self.clean.put(fx, 0, true, self.fresh);
                    old.into_iter().flatten().for_each(|f| give(&self.to, FromGraph::Clean(f)));
                }
                ToGraph::Colour(fx) => {
                    let old = self.colour.put(fx, 0, true, self.fresh);
                    old.into_iter().flatten().for_each(|f| give(&self.to, FromGraph::Colour(f)));
                }
                ToGraph::Adjust(s, amount) => self.colour.each(|c| c.0.adjust(s, amount)),
                ToGraph::Params(p) => self.voice.each(|v| v.set_params(p)),
                ToGraph::Play(shot) => {
                    if let Some(refused) = self.board.play(shot) {
                        give(&self.to, FromGraph::Shot(refused));
                    }
                }
                ToGraph::Stop(pad) => self.board.stop(pad),
            }
        }
    }
}

/// Hands something to the control thread. Freeing it here could stall the audio, so if the control
/// thread has not listened for 256 messages, it is leaked instead.
fn give(to: &SyncSender<FromGraph>, x: FromGraph) {
    if let Err(e) = to.try_send(x) {
        std::mem::forget(e);
    }
}

fn target(on: &AtomicBool) -> f32 {
    if on.load(Relaxed) { 1.0 } else { 0.0 }
}

impl Processor for Graph {
    fn block_frames(&self) -> usize {
        HOP
    }

    fn process(&mut self, x: &[f32], out: &mut [f32]) {
        self.receive();
        if std::mem::take(&mut self.fresh) {
            // Do not fade out of a state from before the pause: "as me" may have been on then.
            self.as_me.now = target(&self.controls.as_me);
            self.compare.now = target(&self.controls.compare);
            (self.hear.now, self.open.now) = (0.0, 0.0);
        }
        let [clean, converted, voice, own, original, sounds, me] = &mut self.a;

        if let Some(f) = self.clean.run(x, clean) {
            give(&self.to, FromGraph::Clean(f));
        }
        if let Some(c) = self.clean.now() {
            self.meters.gain.store(c.0.gain_db().to_bits(), Relaxed);
            let heard = c.0.voice();
            self.voice.each(|p| p.heard = heard);
        }
        if let Some(p) = self.voice.run(clean, converted) {
            give(&self.to, FromGraph::Path(p));
        }
        if let Some(f) = self.colour.run(converted, voice) {
            give(&self.to, FromGraph::Colour(f));
        }

        // The one door for the real voice.
        let lag = self.voice.latency() + self.colour.latency();
        self.own.run(clean, lag, own);
        let as_me = target(&self.controls.as_me);
        for (v, o) in voice.iter_mut().zip(&*own) {
            *v += (o - *v) * smooth(self.as_me.to(as_me));
        }
        self.de_esser.process(voice);
        self.rider.process(voice);

        let lag = lag + self.clean.latency();
        self.meters.latency.store((lag + self.limiters[0].latency()) as u32, Relaxed);
        self.original.run(x, lag, original);

        let energy = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>() / HOP as f32;
        let (loud, dry) = (energy(voice), energy(original));
        if loud > 1e-5 && dry > 1e-7 {
            self.energy[0] += 0.01 * (loud - self.energy[0]);
            self.energy[1] += 0.01 * (dry - self.energy[1]);
        }
        let level = (self.energy[0] / self.energy[1].max(1e-9)).sqrt().clamp(0.25, 16.0);

        let (others_volume, my_volume) = (f32::from_bits(self.controls.others.load(Relaxed)), f32::from_bits(self.controls.me.load(Relaxed)));
        let duck = if self.board.active() { f32::from_bits(self.controls.duck.load(Relaxed)) } else { 1.0 };
        let to = &self.to;
        self.board.run(sounds, |shot| give(to, FromGraph::Shot(shot)));

        let wanted = self.controls.hear.load(Relaxed);
        if !wanted {
            self.cut = false;
            self.howl.reset();
        } else if !self.cut && self.howl.hear(x) {
            self.cut = true;
            give(&self.to, FromGraph::Howl);
        }
        let hear = if wanted && !self.cut { 1.0 } else { 0.0 };
        let (open, compare) = (1.0 - target(&self.controls.muted), target(&self.controls.compare));

        self.tapes[0].write(original);
        self.tapes[1].write(voice);
        for i in 0..HOP {
            let duck = self.duck.to(duck);
            let s = sounds[i];
            sounds[i] = s * self.volumes[0].to(others_volume);
            out[i] = voice[i] * self.open.to(open) * duck + sounds[i];
            let both = voice[i] + (original[i] * self.level.to(level) - voice[i]) * smooth(self.compare.to(compare));
            me[i] = both * self.hear.to(hear) * duck + s * self.volumes[1].to(my_volume);
        }
        self.tapes[2].write(sounds);

        self.limiters[0].process(out);
        self.limiters[1].process(me);

        self.look[0].measure(x);
        self.look[1].measure(out);
    }

    fn monitor(&mut self, out: &mut [f32]) -> bool {
        out.copy_from_slice(&self.a[6]);
        true
    }

    fn idle(&mut self) {
        if self.controls.rest.swap(false, Relaxed) {
            // An engine that came last may still wait there.
            self.receive();
            give(&self.to, FromGraph::Rested(self.voice.take()));
        }
    }

    fn reset(&mut self) {
        self.clean.reset();
        self.voice.reset();
        self.colour.reset();
        self.de_esser.reset();
        self.rider.reset();
        // Pushes out what they hold. Their own reset builds them anew, which allocates.
        self.a[0].fill(0.0);
        for l in &mut self.limiters {
            l.process(&mut self.a[0]);
        }
        self.own.reset();
        self.original.reset();
        self.howl.reset();
        let to = &self.to;
        self.board.clear(|shot| give(to, FromGraph::Shot(shot)));
        self.fresh = true;
    }
}

#[cfg(test)]
mod tests;
