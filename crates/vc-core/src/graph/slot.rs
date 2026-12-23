//! A place in the graph whose content can be exchanged while sound flows.

/// Length of a crossfade, samples.
const FADE: f32 = 1920.0;

/// Something that turns a hop of audio into another one, late by `latency` samples.
pub trait Stage: Send {
    fn run(&mut self, x: &[f32], y: &mut [f32]);
    fn latency(&self) -> usize;
    fn reset(&mut self);
}

struct Part<S> {
    stage: Box<S>,
    /// Samples until its output is the answer to real input.
    lead: usize,
    /// 0..1, linear in time.
    gain: f32,
}

impl<S: Stage> Part<S> {
    /// Adds the output to `y`, fading towards `target`.
    fn run(&mut self, x: &[f32], y: &mut [f32], scratch: &mut [f32], target: f32) {
        self.stage.run(x, scratch);
        if self.lead > 0 {
            self.lead = self.lead.saturating_sub(x.len());
            return;
        }
        for (y, s) in y.iter_mut().zip(scratch) {
            self.gain += (target - self.gain).clamp(-1.0 / FADE, 1.0 / FADE);
            *y += *s * smooth(self.gain);
        }
    }
}

/// S-curve with `smooth(t) + smooth(1 - t) = 1`.
pub fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

pub struct Slot<S> {
    now: Option<Part<S>>,
    next: Option<Part<S>>,
    /// Both run during the exchange. Otherwise the old one fades out before the new one starts,
    /// because the computer could not carry both: a short silence instead of a stutter.
    overlap: bool,
    scratch: Vec<f32>,
}

impl<S: Stage> Slot<S> {
    pub fn new(hop: usize) -> Self {
        Self { now: None, next: None, overlap: true, scratch: vec![0.0; hop] }
    }

    /// Starts the exchange, not before `wait` samples. Returns what is no longer needed: a stage that
    /// never got its turn, or with `cut` (no sound is flowing) the old one at once.
    pub fn put(&mut self, stage: Box<S>, wait: usize, overlap: bool, cut: bool) -> [Option<Box<S>>; 2] {
        self.overlap = overlap;
        let part = Part { lead: stage.latency().max(wait), stage, gain: 0.0 };
        let unused = self.next.replace(part).map(|p| p.stage);
        let old = if cut || self.now.is_none() { std::mem::replace(&mut self.now, self.next.take()) } else { None };
        [unused, old.map(|p| p.stage)]
    }

    /// Fills `y`. Returns the old stage once it has faded out.
    pub fn run(&mut self, x: &[f32], y: &mut [f32]) -> Option<Box<S>> {
        y.fill(0.0);
        let ready = self.next.as_ref().is_some_and(|n| !self.overlap || n.lead == 0);
        if let Some(p) = &mut self.now {
            p.run(x, y, &mut self.scratch, if ready { 0.0 } else { 1.0 });
        }
        if self.overlap && let Some(n) = &mut self.next {
            n.run(x, y, &mut self.scratch, 1.0);
        }
        let gone = ready && self.now.as_ref().is_none_or(|p| p.gain == 0.0);
        if gone { std::mem::replace(&mut self.now, self.next.take()).map(|p| p.stage) } else { None }
    }

    /// Leaves the place empty, at once: only while no sound flows.
    pub fn take(&mut self) -> [Option<Box<S>>; 2] {
        [self.now.take(), self.next.take()].map(|p| p.map(|p| p.stage))
    }

    /// Latency of what is heard, or will be in a moment.
    pub fn latency(&self) -> usize {
        let next = self.next.as_ref().filter(|n| self.overlap && n.lead == 0);
        next.or(self.now.as_ref()).map_or(0, |p| p.stage.latency())
    }
    pub fn now_mut(&mut self) -> Option<&mut S> {
        self.now.as_mut().map(|p| &mut *p.stage)
    }
    pub fn now(&self) -> Option<&S> {
        self.now.as_ref().map(|p| &*p.stage)
    }
    pub fn each(&mut self, mut f: impl FnMut(&mut S)) {
        [&mut self.now, &mut self.next].into_iter().flatten().for_each(|p| f(&mut p.stage));
    }
    pub fn reset(&mut self) {
        for p in [&mut self.now, &mut self.next].into_iter().flatten() {
            p.stage.reset();
            (p.lead, p.gain) = (p.stage.latency(), 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A constant, after a delay of zeros that must never be audible as a dip.
    struct Level(f32, usize, usize);
    impl Stage for Level {
        fn run(&mut self, _: &[f32], y: &mut [f32]) {
            for v in y {
                *v = if self.2 < self.1 { 0.0 } else { self.0 };
                self.2 += 1;
            }
        }
        fn latency(&self) -> usize {
            self.1
        }
        fn reset(&mut self) {
            self.2 = 0;
        }
    }

    fn play(slot: &mut Slot<Level>, hops: usize, retired: &mut usize) -> Vec<f32> {
        let (x, mut y, mut out) = ([0.0; 480], [0.0; 480], Vec::new());
        for _ in 0..hops {
            *retired += slot.run(&x, &mut y).is_some() as usize;
            out.extend(y);
        }
        out
    }

    #[test]
    fn overlapping_exchange_has_no_gap_and_no_step() {
        let (mut s, mut gone) = (Slot::new(480), 0);
        s.put(Box::new(Level(0.5, 700, 0)), 0, true, false);
        let first = play(&mut s, 20, &mut gone);
        assert!(first[..700].iter().all(|v| *v == 0.0) && first[9000] == 0.5);
        s.put(Box::new(Level(0.5, 3000, 0)), 0, true, false);
        let y = play(&mut s, 30, &mut gone);
        assert!(y.iter().all(|v| (v - 0.5).abs() < 1e-3), "{:?}", y.iter().copied().fold(1.0, f32::min));
        assert_eq!((gone, s.latency()), (1, 3000));
    }

    #[test]
    fn without_overlap_only_one_runs_and_silence_is_in_between() {
        let (mut s, mut gone) = (Slot::new(480), 0);
        s.put(Box::new(Level(0.5, 0, 0)), 0, true, false);
        play(&mut s, 20, &mut gone);
        s.put(Box::new(Level(0.8, 960, 0)), 0, false, false);
        let y = play(&mut s, 30, &mut gone);
        assert_eq!((gone, y[14_000]), (1, 0.8));
        let silent = y.iter().filter(|v| **v == 0.0).count();
        assert!((960..2400).contains(&silent), "{silent}");
        assert!(y.windows(2).all(|w| (w[1] - w[0]).abs() < 2e-3), "no click");
    }

    #[test]
    fn a_newer_choice_replaces_one_that_waits() {
        let (mut s, mut gone) = (Slot::new(480), 0);
        s.put(Box::new(Level(0.1, 0, 0)), 0, true, false);
        play(&mut s, 20, &mut gone);
        assert!(s.put(Box::new(Level(0.2, 50_000, 0)), 0, true, false).iter().all(|x| x.is_none()));
        let [unused, _] = s.put(Box::new(Level(0.3, 0, 0)), 0, true, false);
        assert_eq!(unused.unwrap().0, 0.2);
        assert_eq!(*play(&mut s, 20, &mut gone).last().unwrap(), 0.3);
        let [_, old] = s.put(Box::new(Level(0.4, 0, 0)), 0, true, true);
        assert_eq!(old.unwrap().0, 0.3);
    }
}
