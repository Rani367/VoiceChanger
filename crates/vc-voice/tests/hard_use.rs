//! Everything a user, a device or a damaged file can do to the voices. Needs the model folder; without it the tests
//! say so and pass.

use std::{
    ops::ControlFlow,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, MutexGuard},
};
use vc_voice::{
    Converted, LiveEngine, NeuralStudio, Params, Quality, Studio, Voice, VoiceError,
    runtime::Places,
    rvc::{Options, Plan, RvcLive, Threshold},
};

static STUDIO: LazyLock<Option<NeuralStudio>> = LazyLock::new(|| {
    let mut places = Places::of_project().ok()?;
    if !places.models.join("manifest.json").exists() {
        return None;
    }
    places.cache = std::env::temp_dir().join(format!("vc-hard-use-{}", std::process::id()));
    Some(NeuralStudio::open(places, || {}).unwrap())
});

/// One test at a time: they share the computer's matrix unit.
fn studio() -> Option<(&'static NeuralStudio, MutexGuard<'static, ()>)> {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if STUDIO.is_none() {
        println!("SKIPPED: no models");
    }
    Some((STUDIO.as_ref()?, turn))
}

/// A voice that glides around `hz` and says "a", with 200 ms of pause every second.
fn talk(seconds: f32, hz: f32) -> Vec<f32> {
    let mut phase = 0f64;
    (0..(48_000.0 * seconds) as usize)
        .map(|i| {
            let t = i as f64 / 48_000.0;
            phase += f64::from(hz) * (1.0 + 0.15 * (t * 6.0).sin()) / 48_000.0;
            let open = ((t.fract() - 0.1) * 20.0).clamp(0.0, 1.0) * ((0.9 - t.fract()) * 20.0).clamp(0.0, 1.0);
            let sum: f64 = (1..30).filter(|h| f64::from(*h * 48) * f64::from(hz) < 48.0 * 7000.0).map(|h| (std::f64::consts::TAU * phase * f64::from(h)).sin() / f64::from(h)).sum();
            (0.12 * open * sum) as f32
        })
        .collect()
}
/// White noise with a level in dBFS.
fn hiss(n: usize, db: f32) -> Vec<f32> {
    let mut state = 1u32;
    let mut next = move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1 << 23) as f32 - 1.0
    };
    (0..n).map(|_| next() * 3f32.sqrt() * 10f32.powf(db / 20.0)).collect()
}
fn level(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).max(1e-20).log10()
}

/// An engine that waits for its results, with the voice at `at` of the library.
fn engine(s: &NeuralStudio, q: Quality, at: usize) -> RvcLive {
    let mut e = s.rvc().live_with(&Plan { wait: 0, ..s.rvc().guess(q) }, Options { patient: true, ..Options::default() }).unwrap();
    e.set_voice(&s.voices()[at]).unwrap();
    e
}
fn run(e: &mut dyn LiveEngine, x: &[f32]) -> Vec<f32> {
    let n = e.block();
    let mut y = vec![0.0; x.len() / n * n];
    x.chunks_exact(n).zip(y.chunks_exact_mut(n)).for_each(|(x, y)| e.process(x, y));
    y
}
fn on(_: f32) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

#[test]
fn impossible_settings_do_no_harm() {
    let Some((s, _turn)) = studio() else { return };
    let x = talk(1.0, 130.0);
    let mut e = engine(s, Quality::Best, 30);
    let right = level(&run(&mut e, &x));
    for (semitones, expression) in [(f32::NAN, 0.0), (0.0, f32::NAN), (f32::INFINITY, 0.0), (f32::NEG_INFINITY, 0.0), (1e9, 1e9), (-1e9, -1e9), (200.0, 0.0), (-200.0, 1.0)] {
        e.set_params(Params { semitones, expression });
        let y = run(&mut e, &x);
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.5), "{semitones} {expression}");
        // And none of it stays.
        e.set_params(Params::default());
        run(&mut e, &x);
        let again = level(&run(&mut e, &x));
        println!("after {semitones} semitones and {expression}: {again:.1} dBFS, before {right:.1}");
        assert!((again - right).abs() < 3.0);
    }
}

#[test]
fn a_broken_voice_is_refused() {
    let Some((s, _turn)) = studio() else { return };
    let mut e = engine(s, Quality::Best, 30);
    for bad in [f32::NAN, f32::INFINITY] {
        let mut v = Voice::clone(&s.voices()[30]);
        let mut numbers = v.data.vectors[0].to_vec();
        numbers[7] = bad;
        v.data.vectors[0] = numbers.into();
        assert!(matches!(e.set_voice(&Arc::new(v)), Err(VoiceError::Unsupported(_))), "{bad}");
    }
}

#[test]
fn the_same_input_gives_the_same_sound_after_a_reset() {
    let Some((s, _turn)) = studio() else { return };
    let x = talk(1.5, 130.0);
    for primed in [false, true] {
        let mut e = engine(s, Quality::Best, 30);
        if primed {
            e.prime(&x).unwrap();
        }
        let first = run(&mut e, &x);
        e.reset();
        run(&mut e, &hiss(20_160, -20.0));
        e.reset();
        let second = run(&mut e, &x);
        let error = first.iter().zip(&second).map(|(a, b)| a - b).collect::<Vec<_>>();
        println!("primed {primed}: {:.1} dBFS, difference {:.1} dBFS", level(&first), level(&error));
        assert!(first == second);
    }
}

#[test]
fn broken_speech_of_the_user_does_not_break_the_engine() {
    let Some((s, _turn)) = studio() else { return };
    let mut speech = talk(3.0, 130.0);
    (speech[5000], speech[70_000], speech[100_000]) = (f32::NAN, f32::INFINITY, 1e30);
    let mut e = engine(s, Quality::Best, 30);
    e.prime(&speech).unwrap();
    let y = run(&mut e, &talk(2.0, 130.0));
    let right = level(&run(&mut engine(s, Quality::Best, 30), &talk(2.0, 130.0)));
    println!("{:.1} dBFS, without it {right:.1}", level(&y));
    assert!(y.iter().all(|v| v.is_finite()) && (level(&y) - right).abs() < 3.0);
    let hz = s.rvc().median_pitch(&speech).unwrap().unwrap();
    assert!((hz / 130.0 - 1.0).abs() < 0.1, "{hz}");
}

#[test]
fn a_device_that_gives_garbage_is_survived() {
    let Some((s, _turn)) = studio() else { return };
    let x = talk(2.0, 130.0);
    let right = level(&run(&mut engine(s, Quality::Best, 30), &x));
    let cases: [(&str, Vec<f32>); 8] = [
        ("largest numbers", vec![f32::MAX; 24_000]),
        ("1e20 back and forth", (0..24_000).map(|i| if i / 50 % 2 == 0 { 1e20 } else { -1e20 }).collect()),
        ("samples as whole numbers", x[..48_000].iter().map(|v| v * 32768.0).collect()),
        ("a constant", vec![1.0; 48_000]),
        ("clipped", x[..48_000].iter().map(|v| (v * 100.0).clamp(-1.0, 1.0)).collect()),
        ("loud noise", hiss(48_000, -3.0)),
        ("clicks", (0..48_000).map(|i| if i % 4801 == 0 { 1.0 } else { 0.0 }).collect()),
        ("smallest numbers", vec![f32::MIN_POSITIVE / 8.0; 24_000]),
    ];
    for (what, bad) in cases {
        let mut e = engine(s, Quality::Best, 30);
        run(&mut e, &x[..48_000]);
        let during = run(&mut e, &bad);
        assert!(during.iter().all(|v| v.is_finite() && v.abs() <= 1.5), "{what}");
        // The input normalisation remembers four seconds.
        let after = [(); 4].map(|()| level(&run(&mut e, &x)));
        println!("{what}: {:.1} dBFS, then {after:.1?} dBFS every two seconds, without it {right:.1}", level(&during));
        assert!((after[3] - right).abs() < 2.5, "{what}");
    }
}

/// Everything the app can do to a speaking engine, at random moments of a word.
#[test]
fn any_order_of_changes_is_survived() {
    let Some((s, _turn)) = studio() else { return };
    let (voices, x) = (s.voices(), talk(12.0, 130.0));
    let mut state = 7u32;
    let mut dice = |n: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 12) % n
    };
    for (q, patient) in [(Quality::Best, true), (Quality::Fastest, true), (Quality::Balanced, false)] {
        let mut e: Box<dyn LiveEngine> = if patient { Box::new(engine(s, q, 30)) } else { s.live(q).unwrap() };
        let (mut heard, mut resets) = (Vec::new(), 0);
        for x in x.as_chunks::<480>().0 {
            for _ in 0..dice(3) {
                match dice(12) {
                    0..4 => e.set_voice(&voices[dice(voices.len() as u32) as usize]).unwrap(),
                    4..6 => drop(e.change_voice(&voices[dice(voices.len() as u32) as usize])),
                    6..9 => e.set_params(Params { semitones: dice(60) as f32 - 30.0, expression: dice(20) as f32 / 10.0 - 1.0 }),
                    9 | 10 => drop(e.change_step(dice(4) as usize)),
                    _ => {
                        resets += 1;
                        e.reset();
                    }
                }
            }
            let mut y = [0.0; 480];
            e.process(x, &mut y);
            heard.extend(y);
        }
        println!("{q:?}, patient {patient}: {resets} restarts, {:.1} dBFS, peak {:.2}, {} misses", level(&heard), heard.iter().fold(0f32, |m, v| m.max(v.abs())), e.misses());
        assert!(heard.iter().all(|v| v.is_finite() && v.abs() < 1.5) && (!patient || level(&heard) > -45.0));
        // And it still speaks.
        e.reset();
        e.set_voice(&voices[30]).unwrap();
        e.set_params(Params::default());
        assert!(!patient || level(&run(&mut *e, &x[..96_000])) > -20.0);
    }
}

/// A recording at -23 dBFS, where the clean-up brings it. Volunteers' recordings stay on the developer's computer.
fn recording(name: &str) -> Option<Vec<f32>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/sources").join(name).with_extension("wav");
    let Ok(mut r) = hound::WavReader::open(&path) else {
        println!("SKIPPED: no {}", path.display());
        return None;
    };
    let x: Vec<f32> = r.samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect();
    let x = vc_voice::chatterbox::resample(&x, r.spec().sample_rate, 48_000, vc_voice::chatterbox::SHARP);
    let gain = 10f32.powf((-23.0 - level(&x)) / 20.0);
    Some(x.iter().map(|v| v * gain).collect())
}

#[test]
fn a_knock_on_the_microphone_is_soon_forgotten() {
    let Some((s, _turn)) = studio() else { return };
    let Some(x) = recording("Antoni") else { return };
    let right = run(&mut engine(s, Quality::Best, 30), &x);
    let mut worst = 0f32;
    for (what, at, length, db) in [("a knock", 48_000, 4_800, -3.0), ("a shout of noise", 48_000, 24_000, -3.0), ("a loud bang", 48_000, 24_000, 3.0)] {
        let mut knocked = x.clone();
        knocked[at..at + length].iter_mut().zip(hiss(length, db)).for_each(|(a, b)| *a = b.clamp(-1.0, 1.0));
        let y = run(&mut engine(s, Quality::Best, 30), &knocked);
        // Loudness against the undisturbed sound, for every half second after it.
        let from = at + length + 7_200;
        let lost: Vec<f32> = (0..10).map(|i| level(&y[from + i * 24_000..][..24_000]) - level(&right[from + i * 24_000..][..24_000])).collect();
        println!("{what}, {:.1} s: {lost:+.1?} dB", length as f32 / 48_000.0);
        // The networks remember seconds of loudness, so the voice is softer for up to two seconds, and then it is not.
        assert!(lost.iter().all(|d| d.abs() < 9.0), "{what}");
        worst = worst.max(lost[4..].iter().fold(0.0, |m, d| m.max(d.abs())));
    }
    assert!(worst < 2.0, "{worst:.1} dB");
}

#[test]
fn nothing_of_the_original_comes_out() {
    let Some((s, _turn)) = studio() else { return };
    // Noise that the engine cannot know, because no microphone gives it twice: any copy, late or not, shows as a peak.
    let x = [talk(1.0, 130.0), talk(2.0, 130.0).iter().zip(hiss(96_000, -30.0)).map(|(a, b)| a + b).collect(), hiss(48_000, -20.0)].concat();
    let mut e = engine(s, Quality::Best, 30);
    let y = run(&mut e, &x);
    let secret = hiss(96_000, -30.0);
    let energy = |v: &[f32]| v.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
    let alike = |lag: usize| {
        let y = &y[48_000 + lag..][..72_000];
        let sum: f64 = secret[..72_000].iter().zip(y).map(|(a, b)| f64::from(a * b)).sum();
        sum / (energy(&secret[..72_000]) * energy(y)).sqrt()
    };
    let most = (0..24_000).map(|lag| alike(lag).abs()).fold(0.0, f64::max);
    println!("largest correlation with the noise of the input at any delay up to 0.5 s: {most:.4}");
    // Chance gives about 4.5 / sqrt(72000 samples) times the few that count in a coloured sound.
    assert!(most < 0.1);
}

#[test]
fn a_blend_needs_weights_that_make_sense() {
    let Some((s, _turn)) = studio() else { return };
    let v = s.voices();
    let blend = |w: &[f32]| s.blend(&w.iter().enumerate().map(|(i, w)| (v[10 + 20 * i].clone(), *w)).collect::<Vec<_>>(), v[0].info.clone());
    for bad in [&[][..], &[0.0], &[0.0, 0.0], &[-1.0, 2.0], &[f32::NAN], &[1.0, f32::NAN], &[f32::INFINITY, 1.0], &[f32::MAX, f32::MAX], &[-1.0, -1.0]] {
        assert!(matches!(blend(bad), Err(VoiceError::Unsupported(_))), "{bad:?}");
    }
    for good in [&[1.0][..], &[0.0, 1.0], &[1e-30, 1e-30], &[1e30, 1e30], &[1.0; 5]] {
        let b = blend(good).unwrap();
        assert!(b.info.pitch.median > 50.0 && b.info.pitch.median < 400.0 && b.data.vectors.iter().all(|v| v.iter().all(|x| x.is_finite())), "{good:?}: {:?}", b.info.pitch);
    }
    // A part without weight changes nothing, even if nobody knows its pitch.
    let mut unknown = Voice::clone(&v[5]);
    (unknown.info.pitch.low, unknown.info.pitch.median, unknown.info.pitch.high) = (0.0, 0.0, 0.0);
    let b = s.blend(&[(Arc::new(unknown), 0.0), (v[10].clone(), 1.0)], v[0].info.clone()).unwrap();
    assert!((b.info.pitch.median - v[10].info.pitch.median).abs() < 0.1, "{:?}", b.info.pitch);
}

#[test]
fn recordings_of_every_length_and_cancelling_at_every_report() {
    let Some((s, _turn)) = studio() else { return };
    let v = s.voices()[30].clone();
    for (name, mut e) in [("live", s.file_as_live().unwrap()), ("files", s.file().unwrap())] {
        for (rate, lengths) in [(48_000u32, &[0, 1, 479, 481, 48_000][..]), (44_100, &[1, 44_100]), (8_000, &[2]), (192_000, &[481])] {
            for &n in lengths {
                let x: Vec<f32> = talk(1.0, 130.0).into_iter().cycle().take(n).collect();
                let mut told = Vec::new();
                let y: Converted = e.convert(&x, rate, &v, Params::default(), &mut |p| {
                    told.push(p);
                    ControlFlow::Continue(())
                }).unwrap_or_else(|e| panic!("{name}, {n} samples at {rate}: {e}"));
                let wanted = (n as f64 * f64::from(y.rate) / f64::from(rate)).round() as usize;
                assert!(y.audio.len().abs_diff(wanted) <= 1 && y.audio.iter().all(|v| v.is_finite()), "{name}, {n} at {rate}: {} instead of {wanted}", y.audio.len());
                assert!(told.iter().all(|p| (0.0..=1.0).contains(p)) && told.is_sorted(), "{name}, {n} at {rate}: {told:?}");
            }
        }
        assert!(matches!(e.convert(&[0.1; 100], 0, &v, Params::default(), &mut on), Err(VoiceError::Recording(_))), "{name}: a rate of 0");
        let mut broken = talk(2.0, 130.0);
        let right = level(&e.convert(&broken, 48_000, &v, Params::default(), &mut on).unwrap().audio);
        (broken[100], broken[20_000], broken[30_000]) = (f32::NAN, f32::INFINITY, 1e30);
        let y = e.convert(&broken, 48_000, &v, Params::default(), &mut on).unwrap().audio;
        println!("{name}: {:.1} dBFS, with broken samples {:.1}", right, level(&y));
        assert!(y.iter().all(|v| v.is_finite()) && (level(&y) - right).abs() < 3.0, "{name}");

        let x = talk(3.0, 130.0);
        let mut reports = 0;
        let whole = e.convert(&x, 48_000, &v, Params::default(), &mut |_| {
            reports += 1;
            ControlFlow::Continue(())
        });
        let whole = whole.unwrap();
        println!("{name}: {reports} reports for 3 s");
        assert!(reports >= 3, "somebody who stops a job wants it to stop soon");
        for stop in (0..reports).step_by(1 + reports / 7) {
            let mut at = 0;
            let y = e.convert(&x, 48_000, &v, Params::default(), &mut |_| {
                at += 1;
                if at > stop { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            });
            assert_eq!((y, at), (Err(VoiceError::Cancelled), stop + 1), "{name}");
        }
        // Nothing of the stopped jobs is left.
        assert!(e.convert(&x, 48_000, &v, Params::default(), &mut on).unwrap() == whole, "{name}");
    }
}

/// The networks that the user approved have no size with a long look ahead.
#[test]
fn files_like_the_live_voice_with_the_approved_networks() {
    let Some((s, _turn)) = studio() else { return };
    let approved = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/onnx/rvc");
    if !approved.join("content.onnx").exists() {
        return println!("SKIPPED: no approved networks");
    }
    let base = std::env::temp_dir().join(format!("vc-approved-{}", std::process::id()));
    let (models, cache) = (base.join("models"), base.join("cache"));
    for (name, from) in [("rvc", s.rvc().runtime().models().join("rvc")), ("files", s.rvc().runtime().models().join("files")), ("rvc-approved", approved)] {
        std::fs::create_dir_all(models.join(name)).unwrap();
        for f in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            std::fs::hard_link(f.path(), models.join(name).join(f.file_name())).unwrap();
        }
    }
    // What the start-up test leaves where the approved networks keep up.
    let places = Places { models, cache: cache.clone(), ..Places::of_project().unwrap() };
    let key = format!("{}; models {}", s.rvc().runtime().computer(), s.rvc().spec().version());
    let plan = r#"{"networks": "approved", "size": "8_6", "threads": 1, "wait": 7}"#;
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("tuning.json"), format!(r#"{{"key": {key:?}, "tuning": {{"plans": [{plan}, {plan}, {plan}], "loads": [0.7, 0.7, 0.7], "steady": true, "processor": null, "measured": [], "refused": []}}, "tries": 1, "trying": null, "banned": []}}"#)).unwrap();
    let s = NeuralStudio::open(places, || {}).unwrap();
    assert_eq!(s.plan(Quality::Best).size, "8_6");
    assert_eq!(s.plan(Quality::Best).networks, vc_voice::rvc::Networks::Approved);
    let y = s.file_as_live().unwrap().convert(&talk(1.0, 130.0), 48_000, &s.voices()[30], Params::default(), &mut on);
    println!("{:?}", y.as_ref().map(|y| level(&y.audio)));
    assert!(level(&y.unwrap().audio) > -30.0);
    // Their own engine starts every stream in the same way as well.
    let mut e = s.rvc().live_with(&Plan { wait: 0, ..s.plan(Quality::Best) }, Options { patient: true, ..Options::default() }).unwrap();
    e.set_voice(&s.voices()[30]).unwrap();
    let first = run(&mut e, &talk(1.0, 130.0));
    e.reset();
    assert!(first == run(&mut e, &talk(1.0, 130.0)));
    std::fs::remove_dir_all(base).unwrap();
}

/// The largest step between two samples.
fn jump(y: &[f32]) -> f32 {
    y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_faint_room_does_not_switch_the_sound_on_and_off() {
    let Some((s, _turn)) = studio() else { return };
    for db in [-58.0, -59.5, -60.5, -61.5, -63.0, -66.0] {
        let mut e = engine(s, Quality::Best, 30);
        let x = [talk(1.0, 130.0), hiss(4 * 48_000, db)].concat();
        let y = run(&mut e, &x);
        // Loudness per 10 ms, two seconds after the last word.
        let loud: Vec<f32> = y[3 * 48_000..].as_chunks::<480>().0.iter().map(|c| level(c).max(-90.0)).collect();
        let cut = loud.windows(2).filter(|w| w[0] > -65.0 && w[1] <= -90.0).count();
        println!("noise at {db} dBFS: output {:.1} dBFS, cut off {cut} times, {:.0} dBFS at most", level(&y[3 * 48_000..]), loud.iter().fold(-90f32, |m, v| m.max(*v)));
        assert_eq!(cut, 0, "noise at {db} dBFS");
    }
}

#[test]
fn damaged_model_files_are_named() {
    let Some((s, _turn)) = studio() else { return };
    let good = s.rvc().runtime().models().to_path_buf();
    let base = std::env::temp_dir().join(format!("vc-damaged-{}", std::process::id()));
    let folder = |case: &str| -> PathBuf {
        let to = base.join(case);
        for part in ["rvc", "files"] {
            std::fs::create_dir_all(to.join(part)).unwrap();
            for f in std::fs::read_dir(good.join(part)).unwrap() {
                let f = f.unwrap();
                std::fs::hard_link(f.path(), to.join(part).join(f.file_name())).unwrap();
            }
        }
        to
    };
    let open = |models: PathBuf| {
        let places = Places { models, cache: base.join("cache"), ..Places::of_project().unwrap() };
        let s = NeuralStudio::open(places, || {})?;
        s.live(Quality::Best)?;
        s.file().map(|_| ())
    };
    open(folder("good")).unwrap();
    let names = ["rvc/weights.bin", "rvc/speakers48.npy", "rvc/quiet.npz", "rvc/front_8.onnx", "rvc/fcpe.onnx", "files/voices.bin", "files/weights.bin", "files/vocoder.onnx"];
    for (i, name) in names.into_iter().enumerate() {
        let file = name.split('/').next_back().unwrap();
        for case in ["missing", "short", "empty", "changed"] {
            // Hashing the large ones again takes seconds, so they are only cut.
            if case == "changed" && file == "weights.bin" {
                continue;
            }
            let models = folder(&format!("{case}-{i}"));
            let path = models.join(name);
            std::fs::remove_file(&path).unwrap();
            let bytes = || std::fs::read(good.join(name)).unwrap();
            match case {
                "missing" => {}
                "short" => std::fs::write(&path, &bytes()[..1000]).unwrap(),
                "empty" => std::fs::write(&path, []).unwrap(),
                _ => {
                    let mut b = bytes();
                    let middle = b.len() / 2;
                    b[middle] ^= 1;
                    std::fs::write(&path, b).unwrap();
                }
            }
            match open(models) {
                Err(VoiceError::Model(why)) => assert!(why.contains(file), "{case} {name}: {why}"),
                other => panic!("{case} {name}: {other:?}"),
            }
        }
    }
    // Two files in each other's place.
    let models = folder("swapped");
    for (to, from) in [("rvc/decoder_8_6_sme.onnx", "rvc/decoder_4_3_sme.onnx"), ("rvc/decoder_8_6.onnx", "rvc/decoder_4_3.onnx")] {
        std::fs::remove_file(models.join(to)).unwrap();
        std::fs::hard_link(good.join(from), models.join(to)).unwrap();
    }
    let why = open(models).unwrap_err().to_string();
    println!("{why}");
    assert!(why.contains("decoder_8_6"));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "half an hour of sound, about as long to compute"]
fn thirty_minutes_without_drift() {
    let Some((s, _turn)) = studio() else { return };
    let minutes: usize = std::env::var("VC_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(30);
    let threshold = Options { gate: Threshold::Automatic, patient: true, ..Options::default() };
    let mut e = s.rvc().live_with(&Plan { wait: 0, ..s.rvc().guess(Quality::Best) }, threshold).unwrap();
    e.set_voice(&s.voices()[30]).unwrap();
    e.set_params(Params { semitones: 3.0, expression: 0.3 });
    let x = talk(60.0, 130.0);
    let late = e.latency();
    let mut first: Option<Vec<f32>> = None;
    for minute in 0..minutes {
        let y = run(&mut e, &x);
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.5));
        // Loudness per 10 ms: glitches and drift show against the first minutes.
        let loud: Vec<f32> = y.as_chunks::<480>().0.iter().map(|c| level(c).max(-60.0)).collect();
        let hz = s.rvc().median_pitch(&y).unwrap().unwrap_or(0.0);
        let first = first.get_or_insert_with(|| loud.clone());
        let mut far: Vec<f32> = loud.iter().zip(first.iter()).skip(late / 480 + 200).map(|(a, b)| (a - b).abs()).collect();
        far.sort_by(f32::total_cmp);
        println!("minute {minute}: {:.2} dBFS, {hz:.1} Hz, loudness differs by {:.2} dB in the middle, {:.1} dB for one frame in a hundred, peak {:.2}, jump {:.3}, {} MB", level(&y), far[far.len() / 2], far[far.len() * 99 / 100], y.iter().fold(0f32, |m, v| m.max(v.abs())), jump(&y), memory());
        assert!(far[far.len() / 2] < 1.5 && e.misses() == 0);
    }
}

/// The delay in ms at which the loudness of `y` fits that of `x` best, both at 48 kHz.
fn delay(x: &[f32], y: &[f32]) -> i32 {
    let contour = |x: &[f32]| -> Vec<f32> { x.chunks(480).map(|c| level(c).max(-50.0) + 50.0).collect() };
    let (a, b) = (contour(x), contour(y));
    let alike = |lag: i32| -> f32 { a.iter().enumerate().filter_map(|(i, a)| Some(a * b.get(usize::try_from(i as i32 + lag).ok()?)?)).sum() };
    10 * (-50..=50).max_by(|l, m| alike(*l).total_cmp(&alike(*m))).unwrap()
}

#[test]
fn pauses_cost_little_in_files() {
    let Some((s, _turn)) = studio() else { return };
    let mut e = s.file().unwrap();
    let mut took = |x: &[f32]| {
        let started = std::time::Instant::now();
        let y = e.convert(x, 48_000, &s.voices()[30], Params::default(), &mut on).unwrap().audio;
        (started.elapsed().as_secs_f32(), y)
    };
    let words = talk(8.0, 130.0);
    took(&words);
    let ((short, a), (long, b)) = (took(&words), took(&[&words[..], &vec![0.0; 120 * 48_000]].concat()));
    println!("8 s of speech {short:.1} s, with two minutes of silence after it {long:.1} s; {:.0} dBFS there", level(&b[10 * 48_000..]));
    let same = level(&a[..7 * 48_000].iter().zip(&b).map(|(a, b)| a - b).collect::<Vec<_>>());
    assert!(level(&b[10 * 48_000..]) < -90.0 && same < -60.0, "{same}");
    assert!(long < 3.0 * short + 5.0);
}

/// Mostly silence, which costs little, with speech at the start, in the middle and at the end.
#[test]
#[ignore = "an hour of sound, minutes to compute"]
fn an_hour_in_one_file() {
    let Some((s, _turn)) = studio() else { return };
    let (rate, words) = (44_100usize, talk(8.0, 130.0));
    let low = vc_voice::chatterbox::resample(&words, 48_000, rate as u32, vc_voice::chatterbox::SHARP);
    let places = [0, 1800, 3591];
    let mut x = vec![0.0; 3600 * rate];
    places.iter().for_each(|at| x[at * rate..][..low.len()].copy_from_slice(&low));
    for (name, mut e) in [("live", s.file_as_live().unwrap()), ("files", s.file().unwrap())] {
        let (started, before, mut most, mut longest, mut last) = (std::time::Instant::now(), memory(), 0, 0.0f32, std::time::Instant::now());
        let y = e.convert(&x, rate as u32, &s.voices()[30], Params::default(), &mut |_| {
            (most, longest) = (most.max(memory()), longest.max(last.elapsed().as_secs_f32()));
            last = std::time::Instant::now();
            ControlFlow::Continue(())
        });
        let y = y.unwrap().audio;
        let late = places.map(|at| delay(&words, &y[at * 48_000..][..8 * 48_000]));
        let loud = places.map(|at| level(&y[at * 48_000..][..8 * 48_000]));
        println!("{name}: {:.0} s, {before} MB before, {most} MB at most, {longest:.1} s between two reports, speech {late:?} ms late at {loud:.1?} dBFS, {:.0} dBFS between", started.elapsed().as_secs_f32(), level(&y[20 * 48_000..1790 * 48_000]));
        assert_eq!(y.len(), 3600 * 48_000);
        assert!(late.iter().all(|l| l.abs() <= 20) && loud.iter().all(|l| (l - loud[0]).abs() < 2.0));
        assert!(level(&y[20 * 48_000..1790 * 48_000]) < -80.0);
    }
}

/// Memory of this process in MB, as `ps` tells it.
fn memory() -> usize {
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output();
    out.ok().and_then(|o| String::from_utf8(o.stdout).ok()?.trim().parse::<usize>().ok()).unwrap_or(0) / 1024
}
