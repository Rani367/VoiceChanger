//! Conversions take turns. One of them keeps a computer busy by itself, two would each take twice as long, and a
//! live voice needs what is left.

use crate::jobs::Job;
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::Duration,
};

#[derive(Clone, Default)]
pub(crate) struct Turns(Arc<(Mutex<Queue>, Condvar)>);

#[derive(Default)]
struct Queue {
    taken: bool,
    /// How many wait that go first.
    first: usize,
}

/// How long a cancelled job may go on waiting.
const LOOK: Duration = Duration::from_millis(50);

impl Turns {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until nobody else converts. Somebody looks at the screen for those that go `first`; the others are a
    /// queue of files. `None`: the job was stopped before it began.
    pub fn wait(&self, first: bool, job: &Job) -> Option<Turn> {
        let mut turn = Turn { turns: self.clone(), first, mine: false };
        turn.take(job).then_some(turn)
    }
}

/// The right to convert, until it is dropped.
pub(crate) struct Turn {
    turns: Turns,
    first: bool,
    mine: bool,
}

impl Turn {
    fn take(&mut self, job: &Job) -> bool {
        let mut q = self.turns.queue();
        q.first += self.first as usize;
        while !job.is_cancelled() && (q.taken || !self.first && q.first > 0) {
            q = self.turns.0.1.wait_timeout(q, LOOK).unwrap_or_else(|e| e.into_inner()).0;
        }
        q.first -= self.first as usize;
        self.mine = !job.is_cancelled();
        q.taken |= self.mine;
        self.mine
    }

    fn give(&mut self) {
        if std::mem::take(&mut self.mine) {
            self.turns.queue().taken = false;
            self.turns.0.1.notify_all();
        }
    }

    /// Between two pieces of work: steps aside while others go first. False: the job was stopped.
    pub fn go_on(&mut self, job: &Job) -> bool {
        if !self.first && self.turns.queue().first > 0 {
            self.give();
            return self.take(job);
        }
        !job.is_cancelled()
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.give();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// Waits for as long as it takes; a test that hangs has failed.
    fn wait_for(what: impl Fn() -> bool) {
        while !what() {
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_file_steps_aside_for_what_somebody_waits_for() {
        let (turns, log) = (Turns::default(), Arc::new(Mutex::new(Vec::new())));
        let note = |s: &'static str| log.lock().unwrap().push(s);
        std::thread::scope(|scope| {
            let (go, ready) = channel::<()>();
            let file = scope.spawn(|| {
                let job = Job::default();
                let mut t = turns.wait(false, &job).unwrap();
                note("file");
                ready.into_iter().for_each(|()| ());
                // Somebody waits now, so this comes back after them.
                assert!(t.go_on(&job));
                note("file again");
            });
            wait_for(|| !log.lock().unwrap().is_empty());
            // Another file does not push in.
            let other = scope.spawn(|| {
                let _t = turns.wait(false, &Job::default()).unwrap();
                note("other file");
            });
            let take = scope.spawn(|| {
                let mut t = turns.wait(true, &Job::default()).unwrap();
                assert!(t.go_on(&Job::default()), "it does not step aside for itself");
                note("take");
            });
            wait_for(|| turns.queue().first == 1);
            drop(go);
            for t in [file, other, take] {
                t.join().unwrap();
            }
        });
        let log = log.lock().unwrap();
        assert_eq!(log[..2], ["file", "take"]);
        assert_eq!(log.len(), 4);
        assert!(!turns.queue().taken && turns.queue().first == 0);
    }

    #[test]
    fn a_stopped_job_does_not_wait() {
        let (turns, busy, job) = (Turns::default(), Job::default(), Job::default());
        let mut mine = turns.wait(false, &busy).unwrap();
        std::thread::scope(|s| {
            let waits = s.spawn(|| turns.wait(true, &job).is_none());
            wait_for(|| turns.queue().first == 1);
            job.cancel();
            assert!(waits.join().unwrap());
        });
        assert!(mine.go_on(&busy), "nobody waits any more");
        busy.cancel();
        assert!(!mine.go_on(&busy));
        drop(mine);
        assert!(turns.wait(false, &Job::default()).is_some());
    }

    /// A conversion that panics must not keep the turn for ever.
    #[test]
    fn a_crash_gives_the_turn_back() {
        let turns = Turns::default();
        let inside = turns.clone();
        let crash = std::thread::spawn(move || {
            let _t = inside.wait(false, &Job::default());
            panic!("the test asked for this panic");
        });
        assert!(crash.join().is_err());
        assert!(turns.wait(false, &Job::default()).is_some());
    }
}
