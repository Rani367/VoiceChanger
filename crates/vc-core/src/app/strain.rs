//! When the voice engine gets more time, and when it gives some back.

/// Missing blocks less than this far apart are one hiccup, seconds.
const APART: f64 = 0.5;
/// A point fades within this time, seconds.
const FADE: f64 = 10.0;
/// Points at which the engine gets the next step.
const ENOUGH: f64 = 2.5;
/// Speech without a hiccup before a step is taken back, seconds, and the most that it can become.
const CALM: f64 = 60.0;
const LONGEST: f64 = 16.0 * CALM;
/// Below this share of its time the engine may lose some of it.
const ROOM: f32 = 0.7;
/// Above this one no step helps: at most two of its threads work at the same time.
const HOPELESS: f32 = 2.0;

/// **The rule.** A block that is not ready in time is silence. Missing blocks less than half a second apart are one
/// hiccup. A hiccup counts one point, and one more for every second that it goes on; a point fades within ten
/// seconds. At two and a half points the engine gets the next step, which means more delay: after three hiccups within
/// five seconds, or one that lasts two, but never after one or two short ones, however many blocks they cost. An engine
/// that needs more than twice its time gets nothing, because it would be late with any delay: the user is told instead.
///
/// After a minute of speech without a hiccup it goes one step back, if it needs less than 70 % of its time. If it has to
/// go up again before the same time has passed, the smaller step was not enough: the next try comes after twice as
/// long, 16 minutes at most. If it holds, the next one comes after half as long. So it cannot swing up and down.
#[derive(Debug)]
pub(super) struct Strain {
    points: f64,
    /// When the points were last brought up to date.
    at: f64,
    /// The hiccup that is going on: up to when it has been counted, and its last missing block.
    hiccup: Option<(f64, f64)>,
    /// Seconds of speech since the last hiccup or change.
    calm: f64,
    /// Seconds of speech that a step back needs now.
    patience: f64,
    /// Seconds of speech since the last step back, until it has proved right or wrong.
    trial: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Advice {
    Stay,
    More,
    /// It cannot keep up with any delay.
    Hopeless,
    Less,
}

impl Default for Strain {
    fn default() -> Self {
        Self { points: 0.0, at: 0.0, hiccup: None, calm: 0.0, patience: CALM, trial: None }
    }
}

impl Strain {
    /// After an advice other than `Stay` and `Less` the count begins anew. `missing`: a block was not ready since the last look. `speaks`: the engine has something to do. `load`: its
    /// computing time over the length of a block.
    pub fn look(&mut self, now: f64, missing: bool, speaks: bool, load: f32) -> Advice {
        let passed = (now - self.at).max(0.0);
        self.at = now;
        self.points = (self.points - passed / FADE).max(0.0);
        if speaks {
            self.calm += passed;
            self.trial = self.trial.map(|t| t + passed);
        }
        if self.trial.is_some_and(|t| t >= self.patience) {
            // The step back was right.
            self.trial = None;
            self.patience = (self.patience / 2.0).max(CALM);
        }
        if missing {
            self.calm = 0.0;
            match &mut self.hiccup {
                Some((counted, last)) if now - *last < APART => {
                    *last = now;
                    if now - *counted >= 1.0 {
                        *counted += 1.0;
                        self.points += 1.0;
                    }
                }
                other => {
                    *other = Some((now, now));
                    self.points += 1.0;
                }
            }
            if self.points >= ENOUGH {
                self.start_over();
                if load > HOPELESS {
                    return Advice::Hopeless;
                }
                if self.trial.take().is_some() {
                    self.patience = (2.0 * self.patience).min(LONGEST);
                }
                return Advice::More;
            }
        }
        if self.calm >= self.patience && load < ROOM { Advice::Less } else { Advice::Stay }
    }

    /// Seconds of speech since the last hiccup or change.
    pub fn calm(&self) -> f64 {
        self.calm
    }
    /// A step back has been possible for ten seconds of speech.
    pub fn overdue(&self) -> bool {
        self.calm >= self.patience + 10.0
    }

    /// Another engine is at work, or the sound has just started: what was missing until now says nothing about it.
    pub fn start_over(&mut self) {
        (self.points, self.hiccup, self.calm) = (0.0, None, 0.0);
    }

    /// A step back is being tried.
    pub fn went_back(&mut self) {
        self.start_over();
        self.trial = Some(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_audio::sim::Rng;

    /// An engine with a block of 80 ms on a simulated computer. Every step gives it more time, as the real ones do.
    struct Engine {
        now: f64,
        strain: Strain,
        step: usize,
        /// Steps up and down so far, with their times.
        ups: Vec<f64>,
        downs: Vec<f64>,
        blocks: usize,
        missed: usize,
        load: f32,
        /// Until when a new engine is on its way.
        busy: f64,
        highest: usize,
    }

    const BLOCK: f64 = 0.08;
    /// Computing time that each step allows, seconds.
    const TIME: [f64; 5] = [0.06, 0.08, 0.10, 0.12, 0.24];

    impl Engine {
        fn new() -> Self {
            Self { now: 0.0, strain: Strain::default(), step: 0, ups: vec![], downs: vec![], blocks: 0, missed: 0, load: 0.5, busy: 0.0, highest: 0 }
        }
        /// `cost`: seconds that the block at this time needs. Speech without a pause.
        fn run(&mut self, seconds: f64, mut cost: impl FnMut(f64) -> f64) -> &mut Self {
            let end = self.now + seconds;
            while self.now < end {
                let need = cost(self.now);
                self.load += 0.1 * ((need / BLOCK) as f32 - self.load);
                let missing = need > TIME[self.step];
                self.blocks += 1;
                self.missed += missing as usize;
                let advice = self.strain.look(self.now, missing, true, self.load);
                if self.now >= self.busy {
                    match advice {
                        Advice::More if self.step + 1 < TIME.len() => {
                            self.step += 1;
                            self.ups.push(self.now);
                            self.busy = self.now + 1.0;
                        }
                        Advice::Less if self.step > 0 => {
                            self.step -= 1;
                            self.downs.push(self.now);
                            self.strain.went_back();
                            self.busy = self.now + 1.0;
                        }
                        _ => {}
                    }
                }
                self.highest = self.highest.max(self.step);
                self.now += BLOCK;
            }
            self
        }
    }

    /// Another program starts, the disk wakes up: everything is late for a moment, and then it is over.
    #[test]
    fn single_hiccups_change_nothing() {
        for (length, every) in [(0.05, 12.0), (0.3, 12.0), (0.9, 12.0), (1.4, 25.0)] {
            let mut e = Engine::new();
            // Again and again, for an hour.
            e.run(3600.0, |t| if t % every < length { 0.2 } else { 0.04 });
            assert!(e.missed > 50 && e.ups.is_empty(), "{length} s: {} missed, went up at {:?}", e.missed, e.ups);
        }
        // Two short ones right after each other are still chance.
        let mut e = Engine::new();
        e.run(3600.0, |t| if t % 60.0 < 0.1 || (1.0..1.1).contains(&(t % 60.0)) { 0.2 } else { 0.04 });
        assert!(e.ups.is_empty());
    }

    #[test]
    fn real_overload_is_answered_within_two_seconds_and_with_one_step_if_one_is_enough() {
        // Every block needs 70 of 60 ms.
        let mut e = Engine::new();
        e.run(30.0, |_| 0.07);
        assert!(e.ups.len() == 1 && e.ups[0] < 2.2, "{:?}", e.ups);
        // Every sixth block.
        let (mut e, mut n) = (Engine::new(), 0);
        e.run(30.0, |_| {
            n += 1;
            if n % 6 == 0 { 0.075 } else { 0.04 }
        });
        assert!(e.ups.len() == 1 && e.ups[0] < 5.0, "{:?}", e.ups);
        // One in three seconds: rarer, but it does not stop.
        let mut e = Engine::new();
        e.run(60.0, |t| if t % 3.0 < BLOCK { 0.075 } else { 0.04 });
        assert!(e.ups.len() == 1 && e.ups[0] < 15.0, "{:?}", e.ups);
        // Three steps are needed, and no more.
        let mut e = Engine::new();
        e.run(60.0, |_| 0.11);
        assert_eq!((e.ups.len(), e.step), (3, 3));
        assert!(e.ups[2] < 10.0);
    }

    #[test]
    fn a_calm_minute_gives_the_delay_back() {
        let mut e = Engine::new();
        // A game loads for 20 s.
        e.run(20.0, |_| 0.09).run(300.0, |_| 0.04);
        assert_eq!((e.step, e.ups.len(), e.downs.len()), (0, 2, 2), "{:?} {:?}", e.ups, e.downs);
        assert!((60.0..85.0).contains(&e.downs[0]) && (120.0..150.0).contains(&e.downs[1]), "{:?}", e.downs);
        // An engine that needs most of its time keeps what it has.
        let mut e = Engine::new();
        e.run(300.0, |_| 0.065);
        assert_eq!((e.step, e.downs.len()), (1, 0));
    }

    /// A computer on which the small step is always a little too small: the tries become rare.
    #[test]
    fn it_does_not_swing() {
        let (mut e, mut rng) = (Engine::new(), Rng::new(1));
        // Four hours in which one block in ten needs 70 of 60 ms.
        e.run(4.0 * 3600.0, |_| if rng.uniform() < 0.1 { 0.07 } else { 0.045 });
        println!("{} up, {} down in 4 h, {} of {} blocks missed", e.ups.len(), e.downs.len(), e.missed, e.blocks);
        assert!(e.ups.len() <= 20 && e.highest == 1, "{} times up", e.ups.len());
        assert!(e.missed * 1000 < e.blocks, "{} of {}", e.missed, e.blocks);
        // Between two steps in the same direction there is always more time than before, up to 16 minutes.
        let last = e.downs.windows(2).last().unwrap();
        assert!(last[1] - last[0] > 900.0, "{:?}", e.downs);

        // When the computer becomes quiet, it is found out in the end, and the patience comes back.
        let before = e.strain.patience;
        e.run(2.0 * 3600.0, |_| 0.04);
        assert!(e.step == 0 && e.strain.patience < before);
    }

    /// Loads of every kind, for 13 hours of speech: few changes, and never more steps than the worst minute needed.
    #[test]
    fn a_whole_day() {
        for seed in 1..=8 {
            let (mut e, mut rng) = (Engine::new(), Rng::new(seed));
            let mut worst: f64 = 0.0;
            for _ in 0..200 {
                let (base, late) = (0.035 + 0.06 * rng.uniform() * rng.uniform(), 0.02 * rng.uniform());
                worst = worst.max(base + 0.02);
                let mut r = Rng::new((1e6 * rng.uniform()) as u64);
                e.run(30.0 + 400.0 * rng.uniform(), |_| if r.uniform() < late { base + 0.02 } else { base });
            }
            let needed = TIME.iter().position(|t| *t >= worst).unwrap_or(TIME.len() - 1);
            let near = e.downs.iter().flat_map(|d| e.ups.iter().filter(move |u| (0.0..CALM).contains(&(*u - d)))).count();
            println!("seed {seed}: {} up, {} down, {near} within a minute, step {} of {needed} at most, {:.2} % missed", e.ups.len(), e.downs.len(), e.highest, 100.0 * e.missed as f64 / e.blocks as f64);
            assert!(e.highest <= needed && e.missed * 200 < e.blocks && (e.ups.len() as f64) < 10.0 * e.now / 3600.0);
        }
    }

    /// A game takes the fast cores: every block needs five times as long as there is. The delay stays as it is.
    #[test]
    fn no_delay_is_given_where_none_helps() {
        let mut e = Engine::new();
        e.run(60.0, |_| 0.4);
        assert!(e.ups.is_empty() && e.missed == e.blocks);
        // For a second it looks like any other overload, and one step may have been taken then.
        e.run(10.0, |_| 0.04).run(120.0, |t| if t % 40.0 < 10.0 { 0.4 } else { 0.04 });
        assert!(e.highest <= 1, "{:?}", e.ups);
    }

    /// Silence is no proof that the engine keeps up.
    #[test]
    fn pauses_do_not_count_as_calm() {
        let mut s = Strain::default();
        for i in 0..10_000 {
            assert_eq!(s.look(i as f64 * 0.02, false, i < 100, 0.4), Advice::Stay);
        }
        let from = 200.0;
        let back = (0..10_000).find(|i| s.look(from + *i as f64 * 0.02, false, true, 0.4) == Advice::Less).unwrap();
        assert!((back as f64 * 0.02 - (CALM - 2.0)).abs() < 0.1, "after {} s", back as f64 * 0.02);
    }
}
