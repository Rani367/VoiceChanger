//! The graph runs on a real-time thread: it must not allocate or free, whatever is exchanged in it.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    sync::{Arc, atomic::Ordering::*},
};
use vc_audio::Processor;
use vc_core::{
    chain::{self, Cleanup, Colour, Shape},
    graph::{FromGraph, Fx, Graph, HOP, ToGraph, board::Shot, path::*},
    testing::{ToneStudio, speech},
};
use vc_voice::{Params, Quality, Studio};

struct Checked;
thread_local!(static WATCHED: Cell<bool> = const { Cell::new(false) });
thread_local!(static COUNT: Cell<u64> = const { Cell::new(0) });
fn count() {
    if WATCHED.try_with(|c| c.get()).unwrap_or(false) {
        COUNT.with(|c| c.set(c.get() + 1));
    }
}
unsafe impl GlobalAlloc for Checked {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count();
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Checked = Checked;

#[test]
fn the_graph_never_allocates() {
    WATCHED.set(true);
    drop(std::hint::black_box(vec![1u8; 100]));
    WATCHED.set(false);
    assert_eq!(COUNT.replace(0), 2, "the instrument works");

    let studio = ToneStudio::default();
    let (mut g, link) = Graph::new(chain::clean(Cleanup::Normal, 0.0, HOP), Arc::default());
    let health = Arc::new(EngineHealth::default());
    let voices = studio.voices();
    let path = |i: usize, step: usize| {
        let mut e = studio.live_larger(Quality::Balanced, step).unwrap().unwrap();
        e.set_voice(&voices[i]).unwrap();
        Box::new(Path::new(e, Spec { quality: Quality::Balanced, step, round: 0 }, voices[i].clone(), HOP, health.clone()))
    };
    let colour = |i: usize| {
        let all = chain::characters();
        let c = all.get(i % all.len().max(1)).map(|c| chain::Character { id: c.id.clone(), amount: 0.8 });
        Box::new(Fx(Colour::new(Shape { size: 0.3, brightness: -0.4, breath: 0.2, grit: 0.1 }, c.as_ref(), HOP)))
    };
    let mut events: Vec<(usize, Option<ToGraph>)> = Vec::new();
    for i in 0..10 {
        events.push((i * 100, Some(ToGraph::Voice { path: path(i, i % 3), colour: colour(i), overlap: i % 4 != 0 })));
        events.push((i * 100 + 40, Some(ToGraph::Play(Shot { pad: i as u32 % 3, audio: vec![0.1; 30_000].into(), gain: 1.0, looped: i % 2 == 0 }))));
        events.push((i * 100 + 60, Some(ToGraph::Params(Params::default()))));
        events.push((i * 100 + 70, Some(ToGraph::Clean(Box::new(Fx(chain::clean([Cleanup::Off, Cleanup::Strong][i % 2], 0.0, HOP)))))));
        events.push((i * 100 + 75, Some(ToGraph::Adjust(Shape { size: 0.3, breath: 0.6, ..Default::default() }, 0.3))));
        events.push((i * 100 + 80, Some(ToGraph::Stop(None))));
        // Another voice in the engine that is there, with a colour of its own and without, and one that it refuses.
        let mut stranger = (*voices[i]).clone();
        stranger.data.engine = "another".into();
        for (at, voice, own) in [(45, voices[11 - i].clone(), true), (50, voices[i].clone(), false), (90, Arc::new(stranger), true)] {
            events.push((i * 100 + at, Some(ToGraph::Change { voice, params: Params::default(), colour: own.then(|| colour(i + 1)) })));
        }
    }
    // Every other engine takes more time without another one.
    studio.knobs.elastic.store(true, Relaxed);
    for i in 0..10 {
        events.push((i * 100 + 30, Some(ToGraph::Step(i % 3))));
    }
    link.controls.hear.store(true, Relaxed);
    let x = speech(140.0, 11.0, 0.3, 1);
    let (mut a, mut b, mut back, mut stepped, mut times) = ([0.0; HOP], [0.0; HOP], 0, 0, Vec::new());
    for (k, hop) in x.as_chunks::<HOP>().0.iter().enumerate() {
        for (at, m) in &mut events {
            if *at == k && let Some(m) = m.take() {
                assert!(link.to.try_send(m).is_ok());
            }
        }
        link.controls.as_me.store(k % 97 < 20, Relaxed);
        if k == 550 {
            studio.knobs.not_a_number.store(true, Relaxed);
        }
        let t = std::time::Instant::now();
        WATCHED.set(true);
        if k == 700 {
            g.reset();
        }
        a.fill(0.0);
        g.process(hop, &mut a);
        g.monitor(&mut b);
        WATCHED.set(false);
        times.push(t.elapsed());
        // Freed here, on the control side.
        back += link.from.try_iter().inspect(|m| stepped += matches!(m, FromGraph::Stepped(_, true)) as usize).filter(|m| !matches!(m, FromGraph::Howl | FromGraph::Stepped(..))).count();
    }
    // While nobody needs the voice, all engines go to the control side, also one that has not had its turn yet.
    studio.knobs.panic.store(false, Relaxed);
    assert!(link.to.try_send(ToGraph::Voice { path: path(3, 0), colour: colour(3), overlap: true }).is_ok());
    link.controls.rest.store(true, Relaxed);
    let there = studio.knobs.live.load(Relaxed);
    WATCHED.set(true);
    g.idle();
    g.idle();
    WATCHED.set(false);
    let rested: Vec<_> = link.from.try_iter().filter_map(|m| if let FromGraph::Rested(all) = m { Some(all.iter().flatten().count()) } else { None }).collect();
    assert_eq!((rested, there, studio.knobs.live.load(Relaxed)), (vec![2], 2, 0));
    assert!(stepped >= 8, "{stepped} changes of the delay");
    assert_eq!(COUNT.get(), 0, "allocations or frees on the audio thread");
    assert!(back >= 60, "{back} parts came back");
    times.sort();
    let mean = times.iter().sum::<std::time::Duration>() / times.len() as u32;
    println!("everything but the neural voice, per 10 ms: mean {mean:?}, 99 % {:?}, slowest {:?}", times[times.len() * 99 / 100], times[times.len() - 1]);
}
