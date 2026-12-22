//! The coach and the pitch meter on real voices. The recordings are not part of the repository, so
//! this checks nothing where they are missing.

use std::path::{Path, PathBuf};
use vc_core::{
    codec,
    coach::{Coach, Hint},
    level::RATE,
    pitch,
};
use vc_dsp::{level::loudness, resample::convert};

fn recordings() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all: Vec<PathBuf> = ["testdata/sources", "models/voices/vctk"]
        .iter()
        .flat_map(|d| std::fs::read_dir(root.join(d)).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "wav"))
        .collect();
    all.sort();
    all
}

/// Ten seconds of every speaker, in a quiet room with half a second of silence around them.
#[test]
fn the_coach_understands_real_voices() {
    let all = recordings();
    let (mut early, mut odd, mut halves, mut lost) = (0, Vec::new(), Vec::new(), 0);
    let mut rng = vc_audio::sim::Rng::new(4);
    let started = std::time::Instant::now();
    let mut seconds = 0.0;
    for p in all.iter().step_by((all.len() / 30).max(1)) {
        let a = codec::read(p, |_| true).unwrap();
        let mut x = convert(&a.samples, a.rate, RATE);
        x.truncate(480_000);
        // An ordinary microphone level.
        let g = vc_core::level::from_db(-26.0 - loudness(&x).unwrap());
        let said = x.len();
        let mut room = vec![0.0; 24_000];
        room.extend(x.iter().map(|v| (v * g).clamp(-1.0, 1.0)));
        room.extend(vec![0.0; 48_000 * 4]);
        room.iter_mut().for_each(|v| *v += 1.5e-4 * rng.gauss() as f32);
        let mut c = Coach::new(said as f32 / RATE as f32);
        let end = room.chunks(960).position(|x| {
            c.feed(x);
            c.done()
        });
        let r = c.report();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        // Stopping well before the last word would cut the user off.
        early += end.is_none_or(|e| e * 960 < 24_000 + said * 3 / 4) as usize;
        if r.hint != Hint::Good {
            odd.push(format!("{name}: {:?} speech {:.0} noise {:.0}", r.hint, r.speech_level, r.noise_level));
        }
        lost += r.pitch.is_none() as usize;
        // The two halves of a recording are different words of the same person.
        let (first, second) = x.split_at(said / 2);
        if let (Some(a), Some(b)) = (pitch::of(first), pitch::of(second)) {
            halves.push((12.0 * (a.median / b.median).log2()).abs());
        }
        seconds += room.len() as f32 / RATE as f32;
    }
    let n = all.len().div_ceil((all.len() / 30).max(1));
    halves.sort_by(f32::total_cmp);
    let share = halves.iter().filter(|h| **h < 3.0).count();
    println!(
        "{n} speakers: {early} stopped early, {} odd hints {odd:?}, {lost} without pitch; first against second half, {} pairs: median {:.2}, worst {:.2} semitones; {:.0}x real time",
        odd.len(), halves.len(), halves.get(halves.len() / 2).unwrap_or(&0.0), halves.last().unwrap_or(&0.0), seconds / started.elapsed().as_secs_f32()
    );
    assert!(early * 20 <= n && odd.len() * 10 <= n && lost * 10 <= n, "too many mistakes");
    // An octave would be twelve.
    assert!(share * 10 >= halves.len() * 9, "{halves:?}");
}
