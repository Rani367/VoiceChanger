//! Rule 2 of the architecture: once prepared, nothing on the audio path touches the heap.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use vc_dsp::Block;
use vc_dsp::clean::Clean;
use vc_dsp::guard::Guard;
use vc_dsp::level::{Finish, Howl, LIVE_LUFS, Loudness};
use vc_dsp::meter::Meter;
use vc_dsp::resample::{Quality, Resampler};
use vc_dsp::shape::{Shape, Shaper};

struct Counting;

thread_local!(static COUNT: Cell<usize> = const { Cell::new(0) });

// SAFETY: hands everything to the system allocator and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        COUNT.with(|n| n.set(n.get() + 1));
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

#[test]
fn nothing_is_allocated_while_running() {
    for block in [480, 128, 7680] {
        let mut clean = [Clean::new(true), Clean::new(false)];
        clean.iter_mut().for_each(|c| c.prepare(block));
        let (mut shaper, mut finish) = (Shaper::new(), Finish::new(LIVE_LUFS));
        let (mut loudness, mut howl, mut meter) = (Loudness::new(), Howl::new(), Meter::new());
        let mut down = Resampler::new(48_000, 44_100, Quality::Live);
        let mut guard = Guard::new();
        let mut low = vec![0.0; down.max_output(block)];
        let mut audio: Vec<f32> = (0..block * 10)
            .map(|i| (i as f32 * 0.02).sin() * 0.2)
            .collect();

        let before = COUNT.with(Cell::get);
        for round in 0..3 {
            for part in audio.chunks_mut(block) {
                clean.iter_mut().for_each(|c| c.process(part));
                shaper.process(part);
                finish.process(part);
                loudness.push(part);
                howl.hear(part);
                meter.measure(part);
                down.process(part, &mut low);
                for hop in part.as_chunks_mut::<480>().0 {
                    guard.hear(hop, clean[1].voice());
                    guard.learn(&[0.1 * round as f32; 14], 6);
                    guard.pass(hop, 19);
                }
            }
            clean
                .iter_mut()
                .for_each(|c| c.set_strength(round as f32 / 3.0));
            shaper.set(Shape {
                breath: 0.3,
                grit: 0.5,
                brightness: -0.2,
            });
            if round == 1 {
                clean.iter_mut().for_each(Block::reset);
                shaper.reset();
                finish.reset();
                guard.reset();
            }
        }
        assert_eq!(COUNT.with(Cell::get) - before, 0, "blocks of {block}");
    }
}

#[test]
fn nor_when_the_caller_breaks_the_rules() {
    let mut chain = Clean::new(true);
    chain.prepare(480);
    let mut audio = vec![0.1; 48_000];
    audio[5000] = f32::NAN;
    let before = COUNT.with(Cell::get);
    let mut rest = &mut audio[..];
    for size in [1, 7, 480, 33, 4096, 479].into_iter().cycle() {
        let (now, later) = rest.split_at_mut(size.min(rest.len()));
        chain.process(now);
        rest = later;
        if rest.is_empty() {
            break;
        }
    }
    assert_eq!(COUNT.with(Cell::get) - before, 0);
}
