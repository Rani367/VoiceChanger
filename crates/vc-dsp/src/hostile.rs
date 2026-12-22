//! Every block against what a driver, a network or a user can throw at it.

use crate::character::{Character, presets};
use crate::clean::{AutoGain, Clean, Denoiser, Gate};
use crate::filter::HighPass;
use crate::fx::filter::{Shape as Kind, Svf, in_series};
use crate::fx::parts::{Noise, gain};
use crate::fx::psola::{Psola, Shift};
use crate::fx::testing::{db, noise, sine, speech};
use crate::level::{DeEsser, Finish, Howl, LIVE_LUFS, Limiter, Loudness, Rider, loudness};
use crate::meter::Meter;
use crate::resample::convert;
use crate::shape::{Shape, Shaper};
use crate::{Block, RATE};

type Make = Box<dyn Fn() -> Box<dyn Block> + Sync>;

fn shaper(breath: f32, grit: f32, brightness: f32) -> Shaper {
    let mut s = Shaper::new();
    s.set(Shape {
        breath,
        grit,
        brightness,
    });
    s
}

fn everything() -> Vec<(String, Make)> {
    fn one<B: Block + 'static>(
        name: &str,
        make: impl Fn() -> B + Sync + 'static,
    ) -> (String, Make) {
        (name.into(), Box::new(move || Box::new(make())))
    }
    let mut all = vec![
        one("high-pass", HighPass::new),
        one("automatic gain", AutoGain::new),
        one("gate", Gate::new),
        one("clean", || Clean::new(false)),
        one("shaper at 0", Shaper::new),
        one("bright", || shaper(0.0, 0.0, 1.0)),
        one("shaper at 1", || shaper(1.0, 1.0, 1.0)),
        one("de-esser", DeEsser::new),
        one("rider", || Rider::new(LIVE_LUFS)),
        one("limiter", Limiter::new),
        one("finish", || Finish::new(LIVE_LUFS)),
        one("instant", || Psola::new(Shift::new(5.0, 2.0, 75.0))),
    ];
    all.extend(presets().into_iter().map(|p| {
        let id = p.id.clone();
        one(&id, move || Character::new(&p))
    }));
    all
}

/// Blocks of these sizes, in turn.
fn run(block: &mut dyn Block, audio: &[f32], sizes: &[usize]) -> Vec<f32> {
    block.prepare(*sizes.iter().max().unwrap());
    let mut out = audio.to_vec();
    let mut rest = &mut out[..];
    for &size in sizes.iter().cycle() {
        if rest.is_empty() {
            break;
        }
        let (now, later) = rest.split_at_mut(size.min(rest.len()));
        block.process(now);
        rest = later;
    }
    out
}

fn scaled(audio: &[f32], by_db: f32) -> Vec<f32> {
    audio.iter().map(|x| x * gain(by_db)).collect()
}

/// Level of the difference below the level of `b`.
fn apart(a: &[f32], b: &[f32]) -> f32 {
    db(&a.iter().zip(b).map(|(a, b)| a - b).collect::<Vec<_>>()) - db(b)
}

/// Runs the check for every block at the same time.
fn each(all: Vec<(String, Make)>, check: impl Fn(&str, &Make) + Sync) {
    std::thread::scope(|threads| {
        for (name, make) in &all {
            let check = &check;
            threads.spawn(move || check(name, make));
        }
    });
}

#[test]
fn blocks_of_any_size_give_the_same() {
    let hiss = noise(96_000);
    let audio: Vec<f32> = speech(96_000)
        .iter()
        .zip(&hiss)
        .map(|(x, n)| 0.4 * x + 0.003 * n)
        .collect();
    each(everything(), |name, make| {
        let usual = run(&mut *make(), &audio, &[480]);
        for sizes in [&[1][..], &[7], &[128], &[4096], &[1, 7, 480, 33, 4096, 100]] {
            let off = apart(&run(&mut *make(), &audio, sizes), &usual);
            let most = match name {
                // They look ahead as far as the block reaches.
                "automatic gain" | "clean" | "gate" => -50.0,
                // Straight lines between other points.
                "rider" | "finish" => -95.0,
                _ => -120.0,
            };
            assert!(off < most, "{name}, blocks of {sizes:?}: {off} dB");
        }
    });
}

#[test]
fn denoiser_delay_is_true_for_every_block_size() {
    let audio = speech(48_000);
    let usual = run(&mut Denoiser::new(), &audio, &[480]);
    // The last one breaks the rule of `prepare`: one gap at the start, then the sound goes on and the delay is told.
    for (sizes, skip) in [
        (&[1][..], 0),
        (&[7], 0),
        (&[4096], 0),
        (&[480, 960, 4800], 0),
        (&[480, 1, 7, 33], 9600),
    ] {
        let mut denoiser = Denoiser::new();
        let out = run(&mut denoiser, &audio, sizes);
        let late = denoiser.latency() - 1440;
        let off = apart(&out[late + skip..], &usual[skip..]);
        assert!(off < -120.0, "blocks of {sizes:?}: {off} dB");
    }
}

#[test]
fn a_broken_number_is_soon_forgotten() {
    let audio = speech(240_000);
    let mut all = everything();
    all.push((
        "denoiser".into(),
        Box::new(|| Box::new(Denoiser::new()) as Box<dyn Block>),
    ));
    all.push((
        "clean with denoiser".into(),
        Box::new(|| Box::new(Clean::new(true)) as Box<dyn Block>),
    ));
    each(all, |name, make| {
        let same = run(&mut *make(), &audio, &[480]);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, f32::MIN] {
            let mut audio = audio.clone();
            audio[48_000..48_003].fill(bad);
            let out = run(&mut *make(), &audio, &[480]);
            assert!(out.iter().all(|x| x.abs() < 20.0), "{name}, {bad}");
            for (second, most) in [(2, 3.5), (4, 1.6)] {
                let part = second * 48_000..(second + 1) * 48_000;
                let off = db(&out[part.clone()]) - db(&same[part]);
                assert!(
                    off.abs() < most,
                    "{name}, {bad}: {off} dB in second {second}"
                );
            }
        }
    });
}

#[test]
fn a_broken_setting_is_no_setting() {
    let audio = speech(48_000);
    let nan = f32::NAN;
    let mut shaper = Shaper::new();
    shaper.set(Shape {
        breath: nan,
        grit: nan,
        brightness: nan,
    });
    let (mut character, mut clean) = (Character::new(&presets()[0]), Clean::new(true));
    character.set_amount(nan);
    clean.set_strength(nan);
    clean.set_gain_db(nan);
    let mut instant = Psola::new(Shift::new(2.0, 0.0, 75.0));
    instant.set(Shift::new(nan, nan, 75.0));
    let blocks: [&mut dyn Block; 4] = [&mut shaper, &mut character, &mut clean, &mut instant];
    for (i, block) in blocks.into_iter().enumerate() {
        let out = run(block, &audio, &[480]);
        assert!(
            out.iter().all(|x| x.is_finite()) && db(&out[24_000..]) > -40.0,
            "{i}"
        );
    }
}

#[test]
fn a_broken_number_blinds_no_meter() {
    let audio = speech(192_000);
    let mut broken = audio.clone();
    (broken[9000], broken[9001]) = (f32::NAN, f32::INFINITY);
    let look = |audio: &[f32]| {
        let mut meter = Meter::new();
        meter.measure(audio);
        meter.reader().read()
    };
    let (seen, same) = (look(&broken), look(&audio));
    assert!((seen.level_db - same.level_db).abs() < 0.1, "{seen:?}");
    assert!(seen.bands.iter().all(|b| b.is_finite()));

    let mut meter = Loudness::new();
    meter.push(&broken);
    let off = meter.integrated().unwrap() - loudness(&audio).unwrap();
    assert!(off.abs() < 0.5, "{off} LU");

    let mut howl = Howl::new();
    howl.hear(&[f32::NAN; 100]);
    assert!(howl.hear(&scaled(&sine(2000.0, 48_000), -6.0)));
}

/// Highest point of the wave: by the meter everybody uses, and by one of our own with 16 points per sample.
fn true_peaks(audio: &[f32]) -> (f32, f32) {
    let mut meter = ebur128::EbuR128::new(1, 48_000, ebur128::Mode::TRUE_PEAK).unwrap();
    meter.add_frames_f32(audio).unwrap();
    let ours = convert(audio, 48_000, 768_000)
        .iter()
        .fold(1e-9f32, |m, x| m.max(x.abs()));
    (
        20.0 * meter.true_peak(0).unwrap().log10() as f32,
        20.0 * ours.log10(),
    )
}

#[test]
fn nothing_passes_the_limiter() {
    let mut n = Noise::new(9);
    let mut cases: Vec<(String, f32, Vec<f32>)> = [997.0, 8000.0, 15_000.0, 18_000.0, 20_000.0]
        .map(|hz| (format!("{hz} Hz"), -1.0, sine(hz, 24_000)))
        .into();
    let square = |half: usize| {
        (0..24_000usize).map(move |i| {
            if (i / half).is_multiple_of(2) {
                1.0
            } else {
                -1.0
            }
        })
    };
    for half in [2, 5, 7, 48, 401] {
        cases.push((format!("square {half}"), -1.0, square(half).collect()));
    }
    // Energy in the last 2 kHz: there converters disagree about the wave, so only the common meter must agree.
    cases.push(("square 3".into(), -0.4, square(3).collect()));
    cases.push((
        "white".into(),
        -0.4,
        (0..24_000).map(|_| n.step()).collect(),
    ));
    cases.push((
        "signs".into(),
        -0.4,
        (0..24_000).map(|_| n.step().signum()).collect(),
    ));
    let flips = (0..24_000usize).map(|i| {
        if (i % 200 + i / 200).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        }
    });
    cases.push(("flips".into(), -0.4, flips.collect()));
    cases.push(("shout".into(), -0.4, scaled(&speech(48_000), 30.0)));
    for (name, most, audio) in cases {
        for by in [0.0, 12.0] {
            let quiet = vec![0.0; 1000];
            let mut out = [quiet.clone(), scaled(&audio, by), quiet].concat();
            Limiter::new().process(&mut out);
            let (theirs, ours) = true_peaks(&out);
            assert!(
                theirs <= -1.0 && ours <= most,
                "{name}, {by:+} dB: {theirs} and {ours} dBTP"
            );
        }
    }
}

#[test]
fn the_whole_chain_survives_the_worst() {
    let mut n = Noise::new(3);
    let voice = speech(96_000);
    let bad: Vec<f32> = [
        vec![f32::NAN; 480],
        vec![1.0; 9600],
        (0..9600)
            .map(|i| if i / 120 % 2 == 0 { 1.0 } else { -1.0 })
            .collect(),
        (0..9600)
            .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
            .collect(),
        (0..9600).map(|_| 4.0 * n.step()).collect(),
        vec![f32::MAX; 480],
        vec![1e-40; 9600],
    ]
    .concat();
    let audio = [&voice[..], &bad, &voice].concat();
    for p in [&presets()[0], &presets()[4], &presets()[8]] {
        let mut out = run(&mut Clean::new(true), &audio, &[480]);
        out = run(&mut shaper(1.0, 1.0, 1.0), &out, &[480]);
        out = run(&mut Character::new(p), &out, &[480]);
        out = run(&mut Finish::new(LIVE_LUFS), &out, &[480]);
        let (theirs, _) = true_peaks(&out);
        assert!(
            theirs <= -1.0 && out.iter().all(|x| x.is_finite()),
            "{}: {theirs}",
            p.id
        );
        assert!(
            db(&out[out.len() - 48_000..]) > -40.0,
            "{} went silent",
            p.id
        );
    }
}

#[test]
fn a_shout_does_not_spoil_what_follows() {
    let calm = speech(1_200_000);
    let shouting = |from: usize| {
        let mut audio = calm.clone();
        audio[from..from + 96_000]
            .iter_mut()
            .for_each(|x| *x *= gain(18.0));
        audio
    };
    // The shout comes first, so that a character knows nothing else.
    let first = shouting(0);
    each(everything(), |name, make| {
        if presets().iter().all(|p| p.id != name) {
            return;
        }
        let out = run(&mut *make(), &first, &[480]);
        let end = 960_000;
        let off = loudness(&out[end..]).unwrap() - loudness(&calm[end..]).unwrap();
        assert!(off.abs() < 0.5, "{name}: {off} LU");
    });

    let (from, to) = (480_000, 576_000);
    let steady = run(&mut Rider::new(LIVE_LUFS), &calm, &[480]);
    let out = run(&mut Rider::new(LIVE_LUFS), &shouting(from), &[480]);
    for second in 0..10 {
        let part = to + second * 48_000..to + (second + 1) * 48_000;
        let off = db(&out[part.clone()]) - db(&steady[part]);
        assert!(off > -7.0, "{second} s after a shout: {off} dB");
    }
}

#[test]
fn a_breath_does_not_cost_the_next_consonant() {
    let swell = |i: usize, len: usize| (i.min(len - i) as f32 / 1920.0).min(1.0);
    for quiet in (1920..5760).step_by(480) {
        let mut n = Noise::new(5);
        let mut air = Svf::new(Kind::BandPass, 1500.0, 0.7, 0.0);
        let mut hiss = [Svf::new(Kind::HighPass, 4500.0, 0.7, 0.0); 2];
        // Breathing in for 0.36 s, a moment of quiet, a soft s.
        let mut audio = vec![0.0; 96_000];
        audio.extend((0..17_280).map(|i| 0.03 * swell(i, 17_280) * air.step(n.step())));
        audio.extend(vec![0.0; quiet]);
        let start = audio.len();
        audio.extend((0..6720).map(|i| 0.03 * swell(i, 6720) * in_series(&mut hiss, n.step())));
        let mut floor = Noise::new(6);
        audio.iter_mut().for_each(|x| *x += 2e-4 * floor.step());
        let out = run(&mut Gate::new(), &audio, &[480]);
        let s = start + 480..start + 2400;
        let lost = db(&audio[s.clone()]) - db(&out[s]);
        assert!(
            lost < 1.0,
            "{} ms after a breath: {lost} dB of the s lost",
            quiet / 48
        );
    }
}

#[test]
fn a_little_of_a_character_is_as_loud_as_much() {
    let audio = speech(480_000);
    let from = 5 * RATE as usize;
    each(everything(), |name, _| {
        let Some(p) = presets().into_iter().find(|p| p.id == name) else {
            return;
        };
        for amount in [0.03, 0.05, 0.15, 0.5, 1.0] {
            let mut c = Character::new(&p);
            c.set_amount(amount);
            c.reset();
            let out = run(&mut c, &audio, &[480]);
            let off = loudness(&out[from..]).unwrap() - loudness(&audio[from..]).unwrap();
            assert!(off.abs() < 0.5, "{name} at {amount}: {off} LU");
        }
    });
}
