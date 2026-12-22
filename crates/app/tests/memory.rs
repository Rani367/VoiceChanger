//! The app is used for a long time. What it keeps in memory must not grow with the minutes.
//! `MINUTES=30 cargo test -p voice-changer --test memory -- --nocapture`

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use vc_core::{Command, store::Scratch, testing::speech};
use vc_ui::{geom::vec2, input::{Event, NamedKey}};
use voice_changer::{screens::Place, testing::{Bench, noises}};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on to the system's allocator and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        BLOCKS.fetch_add(1, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        BLOCKS.fetch_sub(1, Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

#[test]
fn half_an_hour_of_use() {
    let minutes: f64 = std::env::var("MINUTES").map_or(4.0, |m| m.parse().unwrap());
    let dir = Scratch::new("memory");
    let mut b = Bench::new(1180.0, 760.0, 1.0);
    // Fewer pictures a second, as many things done.
    b.h.step = 1.0 / 20.0;
    noises::write(dir.path(), 2).into_iter().for_each(|f| b.send(Command::AddPad(f)));
    b.send(Command::AddTake(noises::talk(dir.path(), "Talk", 140.0, 1.0, 1)));
    b.send(Command::Choose(b.voice("Saoirse")));
    b.send(Command::Power(true));
    b.run(2.0);
    let words = speech(150.0, 20.0, 0.4, 3);
    let mut seen: Vec<(f64, usize, usize)> = Vec::new();
    let start = b.h.time;
    let mut round = 0;
    while b.h.time - start < minutes * 60.0 {
        round += 1;
        b.say(words.clone());
        for p in Place::ALL {
            b.shell.view.go(p);
            b.run(1.0);
            b.h.move_to(800.0, 400.0);
            for _ in 0..6 {
                b.h.event(Event::Wheel(vec2(0.0, if round % 2 == 0 { 3.0 } else { -3.0 })));
                b.frame();
            }
        }
        b.shell.view.go(Place::Voices);
        b.run(0.8);
        let shown = b.state().library.shown.clone();
        b.send(Command::Choose(shown[round * 7 % shown.len()].clone()));
        b.text("s");
        b.run(0.8);
        b.send(Command::Offset((round % 9) as f32));
        b.text("r");
        b.key(NamedKey::Escape);
        b.text("/");
        b.text(["warm", "bright", "deep"][round % 3]);
        b.run(0.3);
        b.key(NamedKey::Escape);
        b.key(NamedKey::Escape);
        b.send(Command::PlayPad(b.state().board.pads[round % 2].id));
        b.send(Command::Record(true));
        b.run(1.5);
        b.send(Command::Record(false));
        b.run(0.5);
        b.finish_jobs();
        b.run(0.1);
        // Kept as it was: one take.
        while b.state().takes.len() > 1 {
            b.send(Command::DeleteTake(b.state().takes[0].id.clone()));
            b.run(0.1);
        }
        b.finish_jobs();
        b.run(0.1);
        seen.push((b.h.time - start, LIVE.load(Relaxed), BLOCKS.load(Relaxed)));
    }
    for (t, bytes, blocks) in seen.iter().step_by((seen.len() / 12).max(1)) {
        println!("{:5.1} min  {:7.2} MB in {blocks} pieces, {} portraits", t / 60.0, *bytes as f64 / 1e6, b.shell.portraits());
    }
    // The second half against its own beginning: caches are full by then.
    let half = &seen[seen.len() / 2..];
    let mean = |x: &[(f64, usize, usize)], f: fn(&(f64, usize, usize)) -> usize| x.iter().map(f).sum::<usize>() as f64 / x.len() as f64;
    let n = (half.len() / 3).max(1);
    let (a, z) = (&half[..n], &half[half.len() - n..]);
    let span = (z[0].0 - a[0].0) / 60.0;
    let (bytes, blocks) = ((mean(z, |x| x.1) - mean(a, |x| x.1)) / span.max(0.1), (mean(z, |x| x.2) - mean(a, |x| x.2)) / span.max(0.1));
    println!("grows by {:.1} kB and {blocks:.0} pieces a minute", bytes / 1e3);
    // The caches of words and glyphs are full after some eight minutes.
    let most = if minutes < 20.0 { 150_000.0 } else { 10_000.0 };
    assert!(bytes < most, "{:.0} kB more every minute", bytes / 1e3);
}
