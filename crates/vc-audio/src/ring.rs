//! Lock-free single-writer ring addressed by absolute frame position.
//!
//! The writer never waits and never fails: it overwrites the oldest audio. Readers ask for a
//! position range and get zeros for anything not written yet or already overwritten, so a stalled
//! reader or writer can cause silence but never stale or torn audio. Because the position is
//! absolute, a second output can read the same ring without a second copy.
//!
//! Memory ordering is that of a sequence lock: `reserve` is raised before the samples change and
//! `end` after, and a reader checks `reserve` again after copying. Checked with loom
//! (`RUSTFLAGS="--cfg loom" cargo test --release --lib ring`).

#[cfg(loom)]
use loom::sync::{
    Arc,
    atomic::{AtomicU32, AtomicU64, Ordering::*, fence},
};
#[cfg(not(loom))]
use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicU64, Ordering::*, fence},
};

struct Shared {
    buf: Box<[AtomicU32]>,
    /// One past the newest position the writer may be touching.
    reserve: AtomicU64,
    /// One past the newest complete position.
    end: AtomicU64,
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.wire(false);
    }
}

/// The only writer.
pub struct RingWriter(Arc<Shared>);

/// A reader. Clone it for more outputs.
#[derive(Clone)]
pub struct RingReader(Arc<Shared>);

/// Creates a ring for at least `frames` mono frames.
pub fn ring(frames: usize) -> (RingWriter, RingReader) {
    let cap = frames.next_power_of_two();
    let shared = Arc::new(Shared {
        buf: (0..cap).map(|_| AtomicU32::new(0)).collect(),
        // Positions start at `cap`, so `end - cap` never goes below zero.
        reserve: AtomicU64::new(cap as u64),
        end: AtomicU64::new(cap as u64),
    });
    shared.wire(true);
    (RingWriter(shared.clone()), RingReader(shared))
}

impl Shared {
    /// Keeps the samples in physical memory. A ring touches each page only once per turn, so under
    /// memory pressure macOS would compress it, and an IO thread would then wait milliseconds for
    /// the page. Best effort: without it the ring still works.
    fn wire(&self, on: bool) {
        #[cfg(all(unix, not(loom)))]
        {
            let (p, n) = (self.buf.as_ptr().cast(), size_of_val(&*self.buf));
            // SAFETY: the range is exactly our live allocation; locking does not change its contents.
            unsafe { if on { libc::mlock(p, n) } else { libc::munlock(p, n) } };
        }
        let _ = on;
    }

    fn put(&self, n: usize, mut f: impl FnMut(usize) -> f32) {
        let cap = self.buf.len();
        let start = self.end.load(Relaxed);
        let stop = start + n as u64;
        self.reserve.store(stop, Relaxed);
        fence(Release);
        // A block longer than the ring keeps only its newest part.
        for i in n.saturating_sub(cap)..n {
            self.buf[(start + i as u64) as usize & (cap - 1)].store(f(i).to_bits(), Relaxed);
        }
        self.end.store(stop, Release);
    }
}

impl RingWriter {
    pub fn write(&mut self, x: &[f32]) {
        self.0.put(x.len(), |i| x[i]);
    }
    pub fn write_silence(&mut self, n: usize) {
        self.0.put(n, |_| 0.0);
    }
    /// Position the next written frame will get.
    pub fn end(&self) -> u64 {
        self.0.end.load(Relaxed)
    }
}

impl RingReader {
    pub fn capacity(&self) -> usize {
        self.0.buf.len()
    }
    /// One past the newest readable position.
    pub fn end(&self) -> u64 {
        self.0.end.load(Acquire)
    }
    /// Copies `[start, start + out.len())`. Returns how many frames were really available; the rest
    /// of `out` is zero.
    pub fn read(&self, start: u64, out: &mut [f32]) -> usize {
        let cap = self.0.buf.len() as u64;
        let end = self.0.end.load(Acquire);
        let from = start.max(end - cap);
        let to = (start + out.len() as u64).min(end);
        if from >= to {
            out.fill(0.0);
            return 0;
        }
        let (a, b) = ((from - start) as usize, (to - start) as usize);
        out[..a].fill(0.0);
        out[b..].fill(0.0);
        for (i, o) in out[a..b].iter_mut().enumerate() {
            *o = f32::from_bits(self.0.buf[((from + i as u64) & (cap - 1)) as usize].load(Relaxed));
        }
        fence(Acquire);
        // Anything the writer may have reused while we copied is not trustworthy.
        let safe = self.0.reserve.load(Relaxed) - cap;
        if safe > from {
            let lost = ((safe - from) as usize).min(b - a);
            out[a..a + lost].fill(0.0);
            return b - a - lost;
        }
        b - a
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn missing_and_overwritten_frames_read_as_silence() {
        let (mut w, r) = ring(8);
        let p = w.end();
        w.write(&[1.0, 2.0, 3.0]);
        let mut o = [9.0; 5];
        assert_eq!(r.read(p, &mut o), 3);
        assert_eq!(o, [1.0, 2.0, 3.0, 0.0, 0.0]);
        w.write(&[4.0; 7]); // 10 written, 8 kept
        assert_eq!(r.read(p, &mut o), 3);
        assert_eq!(o, [0.0, 0.0, 3.0, 4.0, 4.0]);
        w.write(&(0..20).map(|x| x as f32).collect::<Vec<_>>());
        let mut o = [9.0; 8];
        assert_eq!(r.read(w.end() - 8, &mut o), 8);
        assert_eq!(o[0], 12.0);
        assert_eq!(r.read(w.end() + 5, &mut o), 0);
    }

    /// Real threads, a tiny ring and a reader that keeps falling behind: every frame must be either
    /// its true value or silence.
    #[test]
    fn concurrent_reader_never_sees_a_wrong_frame() {
        let (mut w, r) = ring(256);
        let base = w.end();
        let total = 6_000_000u64;
        let t = std::thread::spawn(move || {
            let mut n = 0u64;
            let mut b = [0.0f32; 48];
            while n < total {
                for (i, x) in b.iter_mut().enumerate() {
                    *x = (1 + (n + i as u64) % 1_000_003) as f32;
                }
                w.write(&b);
                n += b.len() as u64;
                if n.is_multiple_of(4800) {
                    std::thread::yield_now();
                }
            }
        });
        let (mut good, mut lost, mut o) = (0u64, 0u64, [0.0f32; 64]);
        while !t.is_finished() {
            for back in [200u64, 240, 255, 64] {
                let p = r.end().saturating_sub(back).max(base);
                r.read(p, &mut o);
                for (i, &x) in o.iter().enumerate() {
                    let want = (1 + (p + i as u64 - base) % 1_000_003) as f32;
                    if x == want {
                        good += 1;
                    } else {
                        assert_eq!(x, 0.0, "stale or torn frame");
                        lost += 1;
                    }
                }
            }
        }
        t.join().unwrap();
        assert!(good > 1000, "good {good} lost {lost}");
    }
}

#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use std::{collections::BTreeSet, sync::Mutex};

    /// The reader is the spawned thread: loom explores far fewer orders the other way round, and
    /// then misses a wrong `end` ordering. Removing any fence or the second look at `reserve`, or
    /// relaxing `end`, makes this test fail.
    #[test]
    fn every_interleaving_reads_truth_or_silence() {
        static SEEN: Mutex<BTreeSet<[u32; 3]>> = Mutex::new(BTreeSet::new());
        loom::model(|| {
            let (mut w, r) = ring(2);
            let base = w.end();
            w.write(&[1.0]);
            let t = loom::thread::spawn(move || {
                // Position base + 2 reuses the slot of `base`: a stale value would show up as 1.
                let mut o = [0.0; 3];
                r.read(base, &mut o);
                for (got, truth) in o.into_iter().zip([1.0, 2.0, 3.0]) {
                    assert!(got == truth || got == 0.0, "{o:?}");
                }
                SEEN.lock().unwrap().insert(o.map(|x| x as u32));
            });
            w.write(&[2.0]);
            w.write(&[3.0]);
            t.join().unwrap();
        });
        let seen = SEEN.lock().unwrap();
        assert!(seen.contains(&[1, 2, 0]) && seen.contains(&[0, 2, 3]), "explored too little: {seen:?}");
    }
}
