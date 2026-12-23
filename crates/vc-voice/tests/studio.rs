//! Everything joined, as `vc-core` uses it. Needs the model folder; without it the tests say so and pass.

use std::{fs, ops::ControlFlow, path::PathBuf, sync::{Arc, LazyLock}};
use vc_voice::{
    NeuralStudio, Params, Quality, Studio, VoiceError,
    chatterbox::FileVoice,
    library::Library,
    runtime::Places,
    rvc::Networks,
};

static STUDIO: LazyLock<Option<NeuralStudio>> = LazyLock::new(|| {
    let mut places = Places::of_project().ok()?;
    if !places.models.join("manifest.json").exists() {
        return None;
    }
    // Compiled networks are welcome, an earlier answer of the start-up test is not.
    places.cache = std::env::temp_dir().join(format!("vc-studio-{}", std::process::id()));
    Some(NeuralStudio::open(places, || {}).unwrap())
});

/// Every test that cannot run says so.
fn studio() -> Option<&'static NeuralStudio> {
    if STUDIO.is_none() {
        println!("SKIPPED: no models");
    }
    STUDIO.as_ref()
}

/// A tone that glides between 100 and 140 Hz with the overtones of a voice, for `seconds`.
fn hum(seconds: f32) -> Vec<f32> {
    let mut phase = 0f64;
    (0..(48_000.0 * seconds) as usize)
        .map(|i| {
            phase += (120.0 + 20.0 * (i as f64 / 48_000.0 * 6.0).sin()) / 48_000.0;
            (1..20).map(|h| (std::f64::consts::TAU * phase * f64::from(h)).sin() / f64::from(h)).sum::<f64>() as f32 * 0.1
        })
        .collect()
}

fn level(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-20).log10()
}

#[test]
fn every_voice_works_for_both_engines() {
    let Some(s) = studio() else { return };
    let voices = s.voices();
    assert_eq!(voices.len(), Library::built_in().entries.len());
    let mut live = s.live(Quality::Best).unwrap();
    for v in voices.iter() {
        FileVoice::of(v).unwrap();
        live.set_voice(v).unwrap();
    }
    let starters = s.starters();
    assert!(starters.len() == 6 && starters.iter().all(|id| voices.iter().any(|v| v.info.id == *id)));
}

#[test]
fn a_blend_lies_between_and_works_for_both_engines() {
    let Some(s) = studio() else { return };
    let v = s.voices();
    let (a, b) = (v[3].clone(), v[80].clone());
    let blend = s.blend(&[(a.clone(), 1.0), (b.clone(), 1.0)], a.info.clone()).unwrap();
    assert!(blend.info.pitch.median > a.info.pitch.median && blend.info.pitch.median < b.info.pitch.median);
    assert!(blend.data.vectors[0].iter().zip(&*a.data.vectors[0]).zip(&*b.data.vectors[0]).all(|((m, a), b)| (m - (a + b) / 2.0).abs() < 1e-5));
    FileVoice::of(&blend).unwrap();
    s.live(Quality::Best).unwrap().set_voice(&Arc::new(blend)).unwrap();
    assert!(s.blend(&[], a.info.clone()).is_err());
}

#[test]
fn a_slow_computer_gets_more_time_step_by_step() {
    let Some(s) = studio() else { return };
    for q in [Quality::Fastest, Quality::Balanced, Quality::Best] {
        let mut delays = Vec::new();
        for step in 0.. {
            let Some(e) = s.live_larger(q, step).unwrap() else { break };
            delays.push(e.latency() / 48);
        }
        println!("{q:?}: {delays:?} ms");
        assert!(delays.len() >= 3 && delays.is_sorted_by(|a, b| a < b) && *delays.last().unwrap() < 500);
    }
}

#[test]
fn files_can_sound_like_the_live_voice() {
    let Some(s) = studio() else { return };
    let (x, v) = (hum(2.0), s.voices()[60].clone());
    let mut heard = 0.0;
    let mut engine = s.file_as_live().unwrap();
    let y = engine.convert(&x, 48_000, &v, Params { semitones: 5.0, expression: 0.0 }, &mut |p| {
        heard = p;
        ControlFlow::Continue(())
    });
    let y = y.unwrap();
    println!("{:.0} dBFS, progress up to {heard}", level(&y.audio));
    assert!(y.audio.len() == x.len() && y.rate == 48_000 && level(&y.audio) > -40.0 && heard > 0.5);
    let hz = s.rvc().median_pitch(&y.audio).unwrap().unwrap();
    println!("120 Hz and 5 semitones became {hz:.0} Hz");
    assert!((12.0 * (hz / 160.2).log2()).abs() < 1.5);
    assert_eq!(engine.convert(&x, 48_000, &v, Params::default(), &mut |_| ControlFlow::Break(())), Err(VoiceError::Cancelled));
}

/// The networks stay open between recordings. Nothing of one may be heard in the next.
#[test]
fn every_recording_starts_from_nothing() {
    let Some(s) = studio() else { return };
    let (x, v) = (hum(2.0), s.voices());
    let mut engine = s.file_as_live().unwrap();
    let mut make = |i: usize, semitones: f32, x: &[f32]| engine.convert(x, 48_000, &v[i], Params { semitones, expression: 0.0 }, &mut |_| ControlFlow::Continue(())).unwrap().audio;
    let first = make(60, 5.0, &x);
    let loud: Vec<f32> = x.iter().rev().map(|x| 3.0 * x).collect();
    make(10, -4.0, &loud);
    assert!(make(60, 5.0, &x) == first, "the same recording gives the same sound");
}

#[test]
fn a_recording_without_speech_makes_no_voice() {
    let Some(s) = studio() else { return };
    let e = s.clone_voice(&vec![0.0; 6 * 48_000], 48_000, s.voices()[0].info.clone()).unwrap_err();
    println!("{e}");
    assert!(matches!(e, VoiceError::Recording(_)));
}

#[test]
fn a_device_that_took_the_program_down_is_not_tried_again() {
    let Some(s) = studio() else { return };
    // What a second crash during the test of the graphics processor leaves behind. The first might have been somebody
    // who quit the program while it compiled.
    let cache = s.rvc().runtime().cache().to_path_buf();
    let stop = &mut |p: f32| if p > 0.3 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
    assert_eq!(s.rvc().tune(stop), Err(VoiceError::Cancelled));
    fs::create_dir_all(&cache).unwrap();
    let path: PathBuf = cache.join("tuning.json");
    let key = format!("{}; models {}", s.rvc().runtime().computer(), s.rvc().spec().version());
    fs::write(&path, format!(r#"{{"key": {key:?}, "tuning": null, "tries": 0, "trying": "graphics", "falls": 1, "banned": []}}"#)).unwrap();
    let plans = s.rvc().tune(&mut |_| ControlFlow::Continue(())).unwrap();
    let kept = fs::read_to_string(&path).unwrap();
    assert!(kept.contains(r#""banned": ["#) && kept.contains("graphics") && kept.contains(r#""trying": null"#), "{kept}");
    assert_eq!(s.rvc().tuning().as_ref(), Some(&plans));
    println!("{:?}", plans.plans);
    assert!(plans.plans.iter().all(|p| p.networks != Networks::Graphics));

    // At a later start, with an answer that stays: nothing is done, and nobody hears of progress. Whoever does, builds
    // new engines.
    let mut stored: serde_json::Value = serde_json::from_str(&kept).unwrap();
    stored["tries"] = 99.into();
    fs::write(&path, stored.to_string()).unwrap();
    // The first one may still have networks for files to compile.
    s.tune(&mut |_| ControlFlow::Continue(())).unwrap();
    let mut calls = 0;
    let loads = s.tune(&mut |_| {
        calls += 1;
        ControlFlow::Continue(())
    });
    assert_eq!((calls, loads), (0, Ok(Some(plans.loads))));

    // Somebody asks for another test. Stopped, it leaves the answer as it is, and otherwise it really measures.
    assert_eq!(s.tune_again(stop), Err(VoiceError::Cancelled));
    assert_eq!(s.rvc().tuning().as_ref(), Some(&plans));
    let mut furthest = 0.0;
    let again = s.tune_again(&mut |p| {
        furthest = p;
        ControlFlow::Continue(())
    });
    println!("{:?}, then {again:?}", plans.loads);
    assert!(furthest > 0.9, "{furthest}");
    let now = s.rvc().tuning().unwrap();
    match again {
        Ok(loads) => assert!(loads == Some(now.loads) && now.measured != plans.measured, "nothing was measured"),
        // On a busy computer.
        Err(e) => assert!(e.to_string().contains("disturbed") && now == plans, "{e}"),
    }
    fs::remove_dir_all(cache).unwrap();
}
