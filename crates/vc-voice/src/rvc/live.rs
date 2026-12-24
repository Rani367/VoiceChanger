//! The outside of a live engine: takes and gives 10 ms at a time, never waits, and keeps its delay constant.
//!
//! ```text
//!  process -> [ voice-listen: decimate, pitch, content ] -> [ voice-speak: latent, decode, gate ] -> process
//! ```
//! A block is handed to the threads when its last frame arrives, and its result is due `wait` frames later. If it is
//! not there, the listener hears silence and a miss is counted; when it comes late, only what is still due is played.

use super::{
    controls::{Controls, Melody},
    dsp::DECIMATOR_DELAY,
    spec::{HOP16, HOP48, TAIL},
    stage::{Chain, Work},
};
use crate::{LiveEngine, Params, Result, Voice, VoiceError, runtime::Device, sane};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use vc_dsp::{clean::Listener, guard::Guard};

/// Seconds spent on one block.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    pub pitch: f32,
    pub content: f32,
    pub latent: f32,
    pub decoder: f32,
    /// From handing the block in until it is converted.
    pub whole: f32,
}

impl Times {
    /// What the threads computed, without their waiting for each other.
    pub fn work(&self) -> f32 {
        self.pitch + self.content + self.latent + self.decoder
    }
}

/// One block on its way through the threads.
pub struct Job {
    pub started: Instant,
    /// The first block of a new stream.
    pub restart: bool,
    /// From now on, every new stream starts in the state that this block leaves behind.
    pub keep: bool,
    pub controls: Controls,
    pub input: Vec<f32>,
    /// What was said, in the numbers of the first network that speaks.
    pub said: Vec<f32>,
    /// Pitch of the speaker, one value per frame.
    pub hz: Vec<f32>,
    /// How sure it is that the frames of the block that leaves and those after it have a pitch, 0 to 1.
    pub sure: Vec<f32>,
    /// Mean square of the input frames before, in and after the block that leaves.
    pub power: Vec<f32>,
    /// Nothing but silence for a while: the engine stands still.
    pub still: bool,
    pub output: Vec<f32>,
    /// Level in dBFS below which the gate closes.
    pub threshold: f32,
    pub times: Times,
    /// Which stream the block belongs to, and its place there.
    stream: u32,
    number: usize,
}

impl Job {
    pub fn new(s: &Format) -> Self {
        Self {
            started: Instant::now(),
            restart: false,
            keep: false,
            controls: Controls::default(),
            input: vec![0.0; s.block * HOP48],
            said: vec![0.0; s.said],
            hz: vec![0.0; s.hz],
            sure: vec![0.0; s.block + s.look],
            power: vec![0.0; s.block + 2],
            still: false,
            output: vec![0.0; s.block * HOP48],
            threshold: 0.0,
            times: Times::default(),
            stream: 0,
            number: 0,
        }
    }

    /// A graphics driver can go on without an error and give nonsense. And a decoder turns a broken number in its
    /// memory into full volume that never ends: louder than the loudest sine, which no voice is.
    pub fn check_sound(&self) -> Result<()> {
        let power = self.output.iter().map(|y| y * y).sum::<f32>() / self.output.len() as f32;
        // Not a number is not below anything.
        if power < 0.8 { Ok(()) } else { Err(VoiceError::Internal("the networks gave broken sound".into())) }
    }

    /// Fills `power` from 16 kHz audio that ends with the newest sample.
    pub fn measure(&mut self, audio: &[f32], look: usize) {
        let grid = audio.len() - TAIL;
        let around = &audio[grid - HOP16 * (self.power.len() + look - 1)..grid - HOP16 * (look - 1)];
        for (power, x) in self.power.iter_mut().zip(around.as_chunks::<HOP16>().0.iter()) {
            *power = x.iter().map(|x| x * x).sum::<f32>() / HOP16 as f32;
        }
    }
}

/// Lengths that every engine of this module has. Frames of 10 ms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub block: usize,
    pub look: usize,
    /// Numbers in [`Job::said`] and [`Job::hz`].
    pub said: usize,
    pub hz: usize,
}

/// How the engine and its caller meet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meeting {
    /// Frames from the end of a block until its result is due: at least the time it takes to compute.
    pub wait: usize,
    /// For recordings: `process` waits for the result instead of giving silence.
    pub patient: bool,
}

pub struct RvcLive {
    format: Format,
    meeting: Meeting,
    /// [`Meeting::wait`] for the steps of [`crate::Studio::live_larger`] that need no other networks.
    steps: Vec<Option<usize>>,
    chain: Chain<Job>,
    controls: Controls,
    /// The user's own speech, heard before the first sound.
    speech: Option<Arc<[f32]>>,
    /// Blocks that nobody works on.
    ready: Vec<Job>,
    filling: Option<Job>,
    playing: Option<Job>,
    under_way: usize,
    /// Frames in the block that is being filled, blocks handed over, and frames since the stream began.
    at: usize,
    number: usize,
    clock: usize,
    /// Frames of the stream that were due already. When the engine gets more time, they are not played again.
    played: usize,
    stream: u32,
    restart: bool,
    /// The last frame was missing, so the next one fades in.
    dry: bool,
    last: f32,
    misses: u64,
    load: f32,
    times: Times,
    threshold: f32,
    devices: Vec<(&'static str, Device)>,
    /// Tells how sure it is of a pitch, so that only speech is let out.
    pub(super) guarded: bool,
    /// Set if a device never came back from a block.
    pub(super) device_failed: Option<Arc<AtomicBool>>,
}

/// Length of the ramps around missing sound.
const RAMP: usize = 240;
/// The longest that a block takes on a computer that works, however busy it is.
const HUNG: Duration = Duration::from_secs(5);

impl RvcLive {
    pub(super) fn new(format: Format, meeting: Meeting, on_thread: fn(), stages: Vec<(&str, Work<Job>)>, devices: Vec<(&'static str, Device)>, controls: Controls, speech: Option<Arc<[f32]>>) -> Result<Self> {
        let mut e = Self {
            chain: Chain::new(on_thread, stages)?,
            controls, speech, ready: Vec::new(), filling: None, playing: None, under_way: 0, at: 0, number: 0, clock: 0, played: 0, stream: 0,
            restart: true, dry: false, last: 0.0, misses: 0, load: 0.0, times: Times::default(), threshold: 0.0, devices, guarded: false, device_failed: None, format, meeting, steps: Vec::new(),
        };
        e.may_wait(Vec::new());
        Ok(e)
    }

    /// Before the first sound: [`Meeting::wait`] of each step that [`LiveEngine::change_step`] can be asked for. `None`
    /// needs another engine.
    pub fn may_wait(&mut self, steps: Vec<Option<usize>>) {
        self.steps = steps;
        let longest = self.steps.iter().flatten().fold(self.meeting.wait, |a, b| a.max(*b));
        // One is filled and one is played while the others are under way.
        self.ready.resize_with(self.most_under_way(longest) + 2, || Job::new(&self.format));
    }

    /// One more than can be on time, so that a single slow block does not cost its successor.
    fn most_under_way(&self, wait: usize) -> usize {
        wait.div_ceil(self.format.block).max(1) + 1
    }

    /// From the next block on, the threads run at their higher priority. Sound that is asked for does the same.
    pub fn hurry(&self) {
        self.chain.hurry();
    }

    pub fn format(&self) -> &Format {
        &self.format
    }
    pub fn meeting(&self) -> Meeting {
        self.meeting
    }
    /// Where the networks really run.
    pub fn devices(&self) -> &[(&'static str, Device)] {
        &self.devices
    }
    /// Of the last finished block.
    pub fn times(&self) -> Times {
        self.times
    }
    /// Input level in dBFS below which the output is faded out.
    pub fn gate_threshold(&self) -> f32 {
        self.threshold
    }

    /// Takes a finished block from the threads.
    fn collect(&mut self, patient: bool) -> Result<Option<Job>> {
        let job = if patient && self.under_way > 0 { Some(self.chain.finish()?) } else { self.chain.poll()? };
        if let Some(j) = &job {
            self.under_way -= 1;
            (self.times, self.threshold) = (j.times, j.threshold);
            // A pause costs nothing and says nothing.
            if j.times.work() > 0.0 {
                self.load += 0.1 * (j.times.work() * 100.0 / self.format.block as f32 - self.load);
            }
        }
        Ok(job)
    }

    /// Puts a finished block where it belongs. True if there may be another one.
    fn fetch(&mut self, patient: bool) -> Result<bool> {
        let Some(job) = self.collect(patient)? else { return Ok(false) };
        let old = if job.stream == self.stream { self.playing.replace(job) } else { Some(job) };
        self.ready.extend(old);
        Ok(true)
    }

    fn hand_over(&mut self) -> Result<()> {
        let most = self.most_under_way(self.meeting.wait);
        // Blocks of an earlier stream may still be under way.
        while self.playing.is_none() && self.under_way >= most && self.fetch(self.meeting.patient)? {}
        // Too many under way: this block is lost, because later ones would only be later.
        if self.under_way < most && let Some(mut job) = self.filling.take() {
            job.controls = self.controls;
            (job.restart, job.keep) = (std::mem::take(&mut self.restart), false);
            (job.stream, job.number, job.started) = (self.stream, self.number, Instant::now());
            self.chain.start(job)?;
            self.under_way += 1;
        } else {
            // More is asked than the computer can give, or the device hangs.
            self.load = self.load.max(1.0);
        }
        self.number += 1;
        Ok(())
    }

    /// The last sample dies away instead of cutting the wave.
    fn fall_silent(&mut self, output: &mut [f32]) {
        output[..RAMP].iter_mut().enumerate().for_each(|(i, y)| *y = self.last * (1.0 - i as f32 / RAMP as f32));
        (self.dry, self.last) = (true, 0.0);
    }

    fn play(&mut self, output: &mut [f32]) -> Result<()> {
        let due = self.clock.checked_sub(self.format.block - 1 + self.meeting.wait);
        let Some(at) = due.filter(|at| *at >= self.played) else {
            // Before the first sound there is nothing to end.
            if self.played > 0 {
                self.fall_silent(output);
            }
            return Ok(());
        };
        let jump = at > self.played;
        self.played = at + 1;
        let (number, frame) = (at / self.format.block, at % self.format.block);
        while self.playing.as_ref().is_none_or(|p| p.number < number) && self.under_way > 0 && self.fetch(self.meeting.patient)? {}
        match self.playing.as_ref().filter(|p| p.number == number) {
            Some(p) => {
                output.copy_from_slice(&p.output[frame * HOP48..][..HOP48]);
                if std::mem::take(&mut self.dry) || jump {
                    let share = |i| i as f32 / RAMP as f32;
                    output[..RAMP].iter_mut().enumerate().for_each(|(i, y)| *y = *y * share(i) + self.last * (1.0 - share(i)));
                }
                self.last = output[HOP48 - 1];
            }
            None => {
                self.misses += (frame == 0 || !self.dry) as u64;
                self.fall_silent(output);
            }
        }
        Ok(())
    }

    fn step(&mut self, input: &[f32], output: &mut [f32]) -> Result<()> {
        // Only at the start of a block, or old sound would be in the frames before.
        if self.at == 0 && self.filling.is_none() {
            self.filling = self.ready.pop();
        }
        if let Some(job) = &mut self.filling {
            job.input[self.at * HOP48..][..HOP48].iter_mut().zip(input).for_each(|(y, x)| *y = sane(*x, 1.0));
        }
        self.at += 1;
        if self.at == self.format.block {
            self.at = 0;
            self.hand_over()?;
        }
        self.play(output)?;
        self.clock += 1;
        Ok(())
    }

    /// Waits until at most `left` blocks are under way, outside of any stream.
    fn drain(&mut self, left: usize) -> Result<()> {
        while self.under_way > left {
            let job = self.collect(true)?;
            self.ready.extend(job);
        }
        Ok(())
    }

    /// Hands over one whole block, outside of any stream. Both threads work if the one before is still under way.
    fn feed(&mut self, input: &[f32], restart: bool, keep: bool) -> Result<()> {
        self.drain(1)?;
        let mut job = self.ready.pop().ok_or_else(|| VoiceError::Internal("no free block".into()))?;
        job.input.fill(0.0);
        job.input.iter_mut().zip(input).for_each(|(y, x)| *y = sane(*x, 1.0));
        (job.controls, job.restart, job.keep, job.started) = (self.controls, restart, keep, Instant::now());
        self.chain.start(job)?;
        self.under_way += 1;
        Ok(())
    }

    /// Lets the engine hear the speaker and then half a second of silence. Every new stream starts from there.
    pub fn prime(&mut self, speech: &[f32]) -> Result<()> {
        self.prime_while(speech, |_| true).map(drop)
    }

    /// The same for somebody who may lose patience: `go_on` hears how much is done. False if it said no.
    pub fn prime_while(&mut self, speech: &[f32], mut go_on: impl FnMut(f32) -> bool) -> Result<bool> {
        let n = self.format.block * HOP48;
        let silence = vec![0.0; n];
        let (spoken, pause) = (speech.chunks_exact(n), 56 / self.format.block);
        let all = speech.len() / n + pause;
        for (i, x) in spoken.chain(std::iter::repeat_n(&silence[..], pause)).enumerate() {
            if !go_on(i as f32 / all as f32) {
                self.reset();
                return Ok(false);
            }
            self.feed(x, i == 0, i + 1 == all)?;
        }
        self.drain(0)?;
        self.reset();
        Ok(true)
    }

    /// A whole recording at 48 kHz: the result has its length and starts with it. `None` if `go_on`, which hears how
    /// much is done, says no. Only for an engine that is patient.
    pub fn convert_all(&mut self, x: &[f32], mut go_on: impl FnMut(f32) -> bool) -> Option<Vec<f32>> {
        self.reset();
        // Silence after the end lets the last words out.
        let (late, mut last) = (self.latency(), [0.0; HOP48]);
        let mut y = vec![0.0; (x.len() + late).next_multiple_of(HOP48)];
        let mut guard = self.guarded.then(|| (Guard::new(), Listener::new()));
        for (i, y) in y.as_chunks_mut::<HOP48>().0.iter_mut().enumerate() {
            let rest = x.get(i * HOP48..).unwrap_or_default();
            last.fill(0.0);
            last.iter_mut().zip(rest).for_each(|(a, b)| *a = *b);
            self.process(&last, y);
            if let Some((guard, listener)) = &mut guard {
                guard.hear(&last, listener.hear(&last));
                self.pitched().iter().for_each(|(sure, age)| guard.learn(sure, *age));
                guard.pass(y, late / HOP48);
            }
            if i % 25 == 0 && !go_on((i * HOP48) as f32 / (x.len() + late) as f32) {
                return None;
            }
        }
        y.drain(..late);
        y.truncate(x.len());
        Some(y)
    }
}

impl Drop for RvcLive {
    fn drop(&mut self) {
        if !self.chain.end(HUNG) && let Some(failed) = &self.device_failed {
            failed.store(true, Relaxed);
        }
    }
}

impl LiveEngine for RvcLive {
    fn block(&self) -> usize {
        HOP48
    }
    /// Collecting a block, computing it, the lookahead, the tail of the newest feature and the decimator.
    fn latency(&self) -> usize {
        HOP48 * (self.format.block - 1 + self.meeting.wait + self.format.look) + 3 * TAIL + DECIMATOR_DELAY
    }

    /// Runs until three blocks in a row take about as long as the fastest one, then listens to the user's own
    /// speech if it is known.
    fn warm_up(&mut self) -> Result<()> {
        // Pulses at 140 Hz: voiced, so nothing takes a shortcut.
        let input: Vec<f32> = (0..self.format.block * HOP48).map(|i| if i % 343 == 0 { 0.5 } else { 0.0 }).collect();
        let (mut steady, mut best) = (0, f32::MAX);
        for i in 0..20 {
            self.feed(&input, i == 0, false)?;
            self.drain(0)?;
            let t = self.times.whole;
            steady = if t < 1.25 * best { steady + 1 } else { 0 };
            best = best.min(t);
            if steady == 3 {
                break;
            }
        }
        if let Some(speech) = self.speech.clone() {
            self.prime(&speech)?;
        }
        self.reset();
        (self.load, self.misses) = (0.0, 0);
        Ok(())
    }

    fn set_voice(&mut self, voice: &Arc<Voice>) -> Result<()> {
        self.controls.voice.copy_from_slice(super::vector(voice)?);
        Ok(())
    }
    /// The block that is being filled is the first one that speaks with it.
    fn change_voice(&mut self, voice: &Arc<Voice>) -> Option<usize> {
        self.controls.voice.copy_from_slice(super::vector_of(voice)?);
        Some(HOP48 * (self.format.block - 1 + self.meeting.wait - self.at))
    }
    fn change_step(&mut self, step: usize) -> bool {
        let Some(Some(wait)) = self.steps.get(step) else { return false };
        self.meeting.wait = *wait;
        true
    }
    fn set_params(&mut self, p: Params) {
        self.controls.melody = Melody::of(p);
    }

    /// Panics if a thread of the engine has stopped, because then only a new engine helps.
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        self.chain.hurry();
        if let Err(e) = self.step(input, output) {
            panic!("{e}");
        }
    }

    fn reset(&mut self) {
        // What is still under way belongs to the old stream and is thrown away when it arrives.
        self.stream = self.stream.wrapping_add(1);
        self.ready.extend(self.playing.take());
        (self.at, self.number, self.clock, self.played, self.restart, self.dry, self.last) = (0, 0, 0, 0, true, false, 0.0);
    }

    fn pitched(&self) -> Option<(&[f32], usize)> {
        // The newest frame of a block is the last one that was collected for it.
        let judged = |p: &Job| self.clock - (p.number + 1) * self.format.block;
        self.guarded.then(|| self.playing.as_ref().map_or((&[][..], self.clock), |p| (&p.sure[..], judged(p))))
    }
    fn load(&self) -> Option<f32> {
        Some(self.load)
    }
    fn misses(&self) -> u64 {
        self.misses
    }
}
