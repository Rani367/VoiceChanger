//! What can only be checked from outside: no memory is touched on the audio thread, and loudness on real speech.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use vc_dsp::Block;
use vc_dsp::character::{Character, presets};
use vc_dsp::fx::psola::{Psola, Shift};

thread_local!(static CALLS: Cell<usize> = const { Cell::new(0) });

struct Counting;

// SAFETY: hands everything to the system allocator and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A buzz that comes and goes, enough to open every gate and start every pitch follower.
fn buzz(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| {
            let on = i / 9600 % 3 != 2;
            let phase = (i % 400) as f32 / 400.0;
            if on {
                0.3 * (0.5 - phase).powi(3) * 8.0
            } else {
                0.0
            }
        })
        .collect()
}

#[test]
fn nothing_is_allocated_while_running() {
    let mut audio = buzz(96_000);
    for p in presets() {
        let mut c = Character::new(&p);
        c.prepare(480);
        let before = CALLS.get();
        for (i, block) in audio.chunks_mut(480).enumerate() {
            if i % 50 == 0 {
                c.set_amount(i as f32 / 200.0);
            }
            c.process(block);
        }
        c.reset();
        assert_eq!(CALLS.get(), before, "{}", p.id);
        audio = buzz(96_000);
    }
    let mut instant = Psola::new(Shift::new(5.0, 2.0, 75.0));
    let before = CALLS.get();
    for block in audio.chunks_mut(64) {
        instant.set(Shift::new(-3.0, 1.0, 75.0));
        instant.process(block);
    }
    assert_eq!(CALLS.get(), before);
}

fn lufs(audio: &[f32]) -> f64 {
    let mut meter = ebur128::EbuR128::new(1, 48_000, ebur128::Mode::I).unwrap();
    meter.add_frames_f32(audio).unwrap();
    meter.loudness_global().unwrap()
}

/// A studio recording at `level` LUFS, if it is on this computer.
fn recording(dir: &str, voice: &str, level: f64) -> Option<Vec<f32>> {
    let Ok(mut wav) = hound::WavReader::open(format!("{dir}/{voice}_023.wav")) else {
        eprintln!("skipped: no recording of {voice}");
        return None;
    };
    let mut audio: Vec<f32> = wav
        .samples::<i16>()
        .map(|s| s.unwrap() as f32 / 32_768.0)
        .collect();
    let gain = 10f64.powf((level - lufs(&audio)) / 20.0) as f32;
    audio.iter_mut().for_each(|x| *x *= gain);
    Some(audio)
}

/// Recordings are not part of the repository, so this proves something only where they are.
#[test]
fn as_loud_as_before_on_real_speech() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/voices/vctk");
    for voice in ["p226", "p225"] {
        let Some(audio) = recording(dir, voice, -23.0) else {
            continue;
        };
        std::thread::scope(|threads| {
            for p in presets() {
                let audio = &audio;
                threads.spawn(move || {
                    let mut c = Character::new(&p);
                    for from in ["a cold start", "speech it knows"] {
                        let mut out = audio.clone();
                        c.process(&mut out);
                        let off = lufs(&out) - lufs(audio);
                        assert!(
                            off.abs() <= 0.5,
                            "{} on {voice} from {from}: {off:.2} LU",
                            p.id
                        );
                    }
                });
            }
        });
    }
}

/// Loudness of the first words, before a character has got to know the speaker. The compressors make it hard.
#[test]
fn nearly_as_loud_from_the_first_word() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/voices/vctk");
    let voices =
        ["p225", "p245", "p273", "p282", "p315", "p360"].map(|v| (v, recording(dir, v, -20.0)));
    std::thread::scope(|threads| {
        for p in presets() {
            let voices = &voices;
            threads.spawn(move || {
                for (voice, audio) in voices {
                    let Some(audio) = audio else { continue };
                    let mut out = audio.clone();
                    Character::new(&p).process(&mut out);
                    let off = lufs(&out) - lufs(audio);
                    assert!(off.abs() <= 0.8, "{} on {voice}: {off:.2} LU", p.id);
                }
            });
        }
    });
}
