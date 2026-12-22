//! The whole core with the real voice engine, in real time on this computer's audio clock. A recording stands in for
//! the microphone, and the headphones get digital silence: what they would have played is written to a file.
//!
//! `cargo run --release -p voice-changer --example speak -- IN.wav OUT.wav [--voice Serenade] [--then Solstice] [--quality best] [--secs 20]`
//! `--wait 5` presses Start 5 s after the app opened, `--every 1.5` changes back and forth that often, `--data DIR`
//! keeps settings and takes, `--quality auto` lets the app choose, `--later balanced` changes the quality after three
//! quarters of the time.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::{Duration, Instant, SystemTime}};
use vc_audio::{Backend, NativeBackend, ring::ring, synthetic::{SYNTHETIC_MIC_UID, Synthetic}};
use vc_core::{Command::*, Config, Core, Fact, Permission, codec, state::Choice, store::Scratch};
use vc_voice::{NeuralStudio, Quality, Studio, runtime::Places};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut words = std::env::args().skip(1);
    let (from, to) = (PathBuf::from(words.next().ok_or("name a recording")?), PathBuf::from(words.next().ok_or("name a file for the result")?));
    let rest: Vec<String> = words.collect();
    let options: HashMap<&str, &str> = rest.chunks(2).filter_map(|c| Some((c.first()?.strip_prefix("--")?, c.get(1)?.as_str()))).collect();
    let get = |k: &str, or: &'static str| options.get(k).copied().unwrap_or(or).to_owned();
    let seconds: f64 = get("secs", "20").parse()?;

    let speech = codec::read(&from, |_| true).map_err(|e| e.to_string())?;
    let mut x = vc_dsp::resample::convert(&speech.samples, speech.rate, 48_000);
    x.extend(std::iter::repeat_n(0.0, 24_000));
    let native = NativeBackend::new();
    let begin = native.now() + 0.5;
    let heard = Arc::new(x);
    let mic = heard.clone();
    let signal = Arc::new(move |t: f64| if t < begin { 0.0 } else { mic[((t - begin) * 48_000.0) as usize % mic.len()] });
    let (tap, ear) = ring(1 << 23);
    let origin = tap.end();

    let t = Instant::now();
    let studio = Arc::new(NeuralStudio::open(Places::of_project()?, voice_changer::platform::compute_thread)?);
    println!("engine opened in {:.2} s", t.elapsed().as_secs_f64());
    let find = |name: &str| studio.voices().iter().find(|v| v.info.name.eq_ignore_ascii_case(name)).map(|v| v.info.id.clone()).ok_or(format!("no voice called {name}"));
    let (first, then) = (find(&get("voice", "Serenade"))?, options.get("then").map(|n| find(n)).transpose()?);
    let folder = Scratch::new("speak");
    let data = options.get("data").map_or(folder.path().to_path_buf(), PathBuf::from);
    let (wait, every): (f64, f64) = (get("wait", "0").parse()?, get("every", "0").parse()?);
    let core = Core::start(Config { backend: Arc::new(Synthetic::new(native, 0.0, signal, Some(tap))), studio, clock: Arc::new(SystemTime::now), data, wake: Arc::new(|| ()) });
    let quality = |k: &str| match get(k, "best").as_str() { "auto" => None, "fastest" => Some(Quality::Fastest), "balanced" => Some(Quality::Balanced), _ => Some(Quality::Best) };
    let mut later = options.contains_key("later");
    core.send(Tell(Fact::Microphone(Permission::Granted)));
    core.send(Microphone(Choice::Device { uid: SYNTHETIC_MIC_UID.into(), name: "Synthetic microphone".into() }));
    core.send(SetQuality(quality("quality")));
    core.send(Choose(first.clone()));
    core.send(HearMyself { on: true, anyway: true });
    std::thread::sleep(Duration::from_secs_f64(wait));
    core.send(Power(true));

    // Where the result file stands now, for finding a moment of this list in it.
    let place = || (ear.end() - origin) as f64 / 48_000.0;
    let (mut heard_to, mut sounds, mut next_change) = (origin, false, f64::MAX);
    let (t, mut said, mut speaks, mut switched) = (Instant::now(), String::new(), None, None);
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let (now, s) = (t.elapsed().as_secs_f64(), core.state());
        let mut new = vec![0.0f32; (ear.end() - heard_to) as usize];
        ear.read(heard_to, &mut new);
        heard_to += new.len() as u64;
        if !sounds && new.iter().any(|v| v.abs() > 1e-3) {
            println!("{now:6.2} s  first sound, at {:.3} s of the file", place());
            sounds = true;
        }
        let l = &s.live;
        let line = format!(
            "missed {} voice {:?} loading {:?} silent {:?} hear {:?} delay {:?} ms, step {}, {:?}{}, notices {:?}",
            core.meters().misses(), l.voice.as_ref().map(|v| &*v.0), l.loading.as_ref().map(|v| &*v.0), l.silent, l.hear, l.hear_ms, l.step, s.quality.now, if s.quality.measuring { " measuring" } else { "" }, s.notices.iter().map(|n| n.problem.title()).collect::<Vec<_>>()
        );
        if line != said {
            println!("{now:6.2} s  load {:3} %  {line}", l.load);
            said = line;
        }
        if speaks.is_none() && l.voice.as_ref() == Some(&first) {
            println!("{now:6.2} s  first voice ready");
            speaks = Some(now);
        }
        if let (Some(at), Some(next), None) = (speaks, &then, switched) && now > at + seconds / 2.0 {
            println!("{now:6.2} s  chosen, at {:.3} s of the file", place());
            core.send(Choose(next.clone()));
            switched = Some(now);
            next_change = if every > 0.0 { now + every } else { f64::MAX };
        }
        if let (Some(at), Some(next)) = (switched, &then) && l.voice.as_ref() == Some(next) && at > 0.0 {
            println!("{now:6.2} s  other voice speaks {:.0} ms after it was chosen", 1e3 * (now - at));
            switched = Some(-1.0);
        }
        if let Some(next) = then.as_ref().filter(|_| now > next_change) {
            let other = if s.sound.as_ref().is_some_and(|x| x.voice == *next) { &first } else { next };
            println!("{now:6.2} s  chosen {}, at {:.3} s of the file", other.0, place());
            core.send(Choose(other.clone()));
            next_change = now + every;
        }
        if later && speaks.is_some_and(|at| now > at + 0.75 * seconds) {
            println!("{now:6.2} s  another quality, at {:.3} s of the file", place());
            core.send(SetQuality(quality("later")));
            later = false;
        }
        if speaks.is_some_and(|at| now > at + seconds) || now > 90.0 {
            println!("{now:6.2} s  load at the end {} %, {} blocks missed, delay {:?} ms", l.load, core.meters().misses(), l.hear_ms);
            break;
        }
    }
    drop(core);
    let mut y = vec![0.0f32; (ear.end() - origin) as usize];
    ear.read(origin, &mut y);
    codec::write(&to, &y, codec::Format::Wav, true).map_err(|e| e.to_string())?;
    println!("wrote {}", to.display());
    Ok(())
}
