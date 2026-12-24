//! Plays a script of commands to the whole core with the real voice engine, in real time on this computer's audio clock.
//! Recordings stand in for the microphone, and the headphones get digital silence. `docs/proof.md` has the results, and
//! `tools/ml/proof` the programs that write the scripts and read what comes out.
//!
//! `cargo run --release -p voice-changer --example prove -- SCRIPT OUT`
//!
//! A line of the script is a time in seconds and a command:
//!
//! ```text
//! 0    say testdata/sources/Antoni.wav 6      from its sixth second on; whatever is said ends when something else begins
//! 0    voice Serenade
//! 5.5  mute on          also: me on, hear on, power on, quality best|balanced|fastest|auto, noise off|pauses|normal|strong
//! 6    character robot 0.5      `character off` ends it
//! 8    convert FILE     8 take FILE     8 record on
//! 9    read FILE        reads the line of the first run, with FILE as the user
//! 30   end
//! ```
//! Lines without a time come first: `voice`, `quality` and so on as the app would remember them, and `start`, which switches
//! the voice on. Then second 0 is when it can be heard: in the headphones, or after `others` what other apps get, which goes
//! to the usual output as silence.
//!
//! OUT gets `in.wav` and `out.wav`, sample by sample in step apart from the delay, and `log.jsonl` with every change of the state.

use std::{
    collections::HashMap,
    fmt::Write as _,
    io::Write as _,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicU64, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime},
};
use vc_audio::{Backend, Direction, NativeBackend, ring::ring, synthetic::{SYNTHETIC_MIC_UID, Synthetic}};
use vc_core::{
    Command::*, Config, Core, Fact, Permission, State, chain::{Character, Cleanup}, codec,
    state::{Choice, Export, Progress, Sound},
    store::Scratch,
};
use vc_voice::{NeuralStudio, Quality, Studio, VoiceId, runtime::Places};

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

/// Megabytes that this program holds now, the most it ever held, the seconds of processor time it used, and the billions of
/// instructions: a quiet computer runs slower, and then the same work takes more time.
fn usage() -> (u64, u64, f64, f64) {
    #[cfg(target_os = "macos")]
    // SAFETY: the structures belong to what is asked for.
    unsafe {
        let (mut i, mut r): (libc::rusage_info_v4, libc::rusage) = (std::mem::zeroed(), std::mem::zeroed());
        libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut i).cast());
        libc::getrusage(libc::RUSAGE_SELF, &raw mut r);
        let cpu = [r.ru_utime, r.ru_stime].iter().map(|t| t.tv_sec as f64 + t.tv_usec as f64 / 1e6).sum();
        (i.ri_phys_footprint >> 20, i.ri_lifetime_max_phys_footprint >> 20, cpu, i.ri_instructions as f64 / 1e9)
    }
    #[cfg(not(target_os = "macos"))]
    (0, 0, 0.0, 0.0)
}

fn load_average() -> f64 {
    #[cfg(unix)]
    {
        let mut l = [0.0f64];
        // SAFETY: writes one number into the array.
        if unsafe { libc::getloadavg(l.as_mut_ptr(), 1) } == 1 {
            return l[0];
        }
    }
    0.0
}

/// What is said, from which moment.
struct Line {
    at: f64,
    sound: Arc<Vec<f32>>,
    from: usize,
}

/// A quiet room, because exact zeros would mean that the microphone is dead, and in it the last line that has begun.
fn microphone(lines: &[Line], t: f64) -> f32 {
    let room = ((t * 91_457.3).sin() * 43_758.547).fract() as f32 * 1e-4;
    let line = lines.partition_point(|l| l.at <= t).checked_sub(1).map(|i| &lines[i]);
    room + line.and_then(|l| l.sound.get(l.from + ((t - l.at) * 48_000.0) as usize)).copied().unwrap_or(0.0)
}

fn quality(s: &str) -> Option<Quality> {
    match s {
        "best" => Some(Quality::Best),
        "balanced" => Some(Quality::Balanced),
        "fastest" => Some(Quality::Fastest),
        _ => None,
    }
}

/// The parts of the state that this tool looks at, as one line of JSON without the time.
fn picture(s: &State, misses: u64) -> String {
    let (l, name) = (&s.live, |v: &Option<VoiceId>| v.as_ref().and_then(|v| s.library.voices.iter().find(|x| x.info.id == *v)).map_or(String::new(), |v| v.info.name.clone()));
    let mut text = format!(
        r#""misses":{misses},"voice":"{}","loading":"{}","silent":"{:?}","hear":"{:?}","delay":{},"step":{},"quality":"{:?}","measuring":{},"reading":{}"#,
        name(&l.voice), name(&l.loading), l.silent, l.hear, l.hear_ms.or(l.delay_ms).unwrap_or(0), l.step, s.quality.now, s.quality.measuring, s.reading.is_some()
    );
    let done = |p: &Progress| *p == Progress::Done;
    let versions = s.takes.first().map_or(0, |t| t.versions.iter().filter(|v| done(&v.progress)).count());
    let files = s.files.iter().filter(|f| done(&f.progress)).count();
    let notices = s.notices.iter().map(|n| format!("{:?}", n.problem.title())).collect::<Vec<_>>().join(",");
    let _ = write!(text, r#","takes":{},"versions":{versions},"files":{files},"of":{},"notices":[{notices}]"#, s.takes.len(), s.files.len());
    text
}

fn main() -> Fallible<()> {
    let mut words = std::env::args().skip(1);
    let (script, out) = (words.next().ok_or("name a script")?, PathBuf::from(words.next().ok_or("name a folder")?));
    std::fs::create_dir_all(&out)?;
    let script = std::fs::read_to_string(script)?;
    let (mut first, mut later, mut lines, mut known) = (Vec::new(), Vec::new(), Vec::new(), HashMap::new());
    for l in script.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let words: Vec<&str> = l.split_whitespace().collect();
        let Ok(at) = words[0].parse::<f64>() else {
            first.push(words);
            continue;
        };
        if let ["say" | "read", file, from @ ..] = &words[1..] {
            if !known.contains_key(*file) {
                let a = codec::read(&PathBuf::from(file), |_| true).map_err(|e| format!("{file}: {e}"))?;
                known.insert(file.to_string(), Arc::new(vc_dsp::resample::convert(&a.samples, a.rate, 48_000)));
            }
            let from: f64 = from.first().map_or(Ok(0.0), |f| f.parse())?;
            // Somebody who is asked to read needs a moment.
            let wait = if words[1] == "read" { 0.5 } else { 0.0 };
            lines.push(Line { at: at + wait, sound: known[*file].clone(), from: (from * 48_000.0) as usize });
        }
        later.push((at, words[1..].to_vec()));
    }

    let native = NativeBackend::new();
    let _ = native.now();
    let clock = NativeBackend::new();
    let lines = Arc::new(lines);
    // Host time of second 0.
    let zero = Arc::new(AtomicU64::new(f64::INFINITY.to_bits()));
    let (said, begins) = (lines.clone(), zero.clone());
    let signal = Arc::new(move |t: f64| microphone(&said, t - f64::from_bits(begins.load(Relaxed)).min(t + 1e6)));
    let (tap, ear) = ring(1 << 20);
    let t = Instant::now();
    let studio = Arc::new(NeuralStudio::open(Places::of_project()?, voice_changer::platform::compute_thread)?);
    println!("engine opened in {:.2} s", t.elapsed().as_secs_f64());
    let voices = studio.voices();
    let folder = Scratch::new("prove");
    let core = Core::start(Config {
        backend: Arc::new(Synthetic::new(native, 0.0, signal, Some(tap))), studio, clock: Arc::new(SystemTime::now), data: folder.path().to_path_buf(), wake: Arc::new(|| ()),
    });
    let find = |n: &str| voices.iter().find(|v| v.info.name.eq_ignore_ascii_case(n)).map(|v| v.info.id.clone()).ok_or(format!("no voice called {n}"));
    let run = |words: &[&str]| -> Fallible<()> {
        let command = match words {
            ["voice", n] => Choose(find(n)?),
            ["quality", q] => SetQuality(quality(q)),
            ["mute", on] => Mute(*on == "on"),
            ["me", on] => SpeakAsMe(*on == "on"),
            ["hear", on] => HearMyself { on: *on == "on", anyway: true },
            ["power", on] => Power(*on == "on"),
            ["record", on] => Record(*on == "on"),
            ["noise", n] => SetCleanup(match *n { "off" => Cleanup::Off, "pauses" => Cleanup::Pauses, "normal" => Cleanup::Normal, _ => Cleanup::Strong }),
            ["character", "off"] => SetCharacter(None),
            ["character", id, amount] => SetCharacter(Some(Character { id: id.to_string(), amount: amount.parse()? })),
            ["pitch", x] => Offset(x.parse()?),
            ["convert", f] => ConvertFiles(vec![std::path::absolute(f)?], Sound { voice: find("Tundra")?, tuning: Default::default() }, codec::Format::Wav),
            ["take", f] => AddTake(std::path::absolute(f)?),
            ["read", _] => ReadLine,
            ["say", ..] => return Ok(()),
            _ => return Err(format!("unknown command {words:?}").into()),
        };
        core.send(command);
        Ok(())
    };
    core.send(Tell(Fact::Microphone(Permission::Granted)));
    core.send(Microphone(Choice::Device { uid: SYNTHETIC_MIC_UID.into(), name: "Synthetic microphone".into() }));
    core.send(SetExport(Export { folder: Some(folder.path().join("files")), ..Default::default() }));
    let (mut starts, mut others) = (false, false);
    for words in &first {
        if words[0] == "others" {
            others = true;
            core.send(UseCable(clock.default_device(Direction::Output)?));
        } else if words[0] == "start" {
            starts = true;
            core.send(HearMyself { on: !others, anyway: true });
            core.send(Power(true));
        } else {
            run(words)?;
        }
    }
    let begun = Instant::now();
    while starts && begun.elapsed().as_secs() < 60 && core.state().live.voice.is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    if starts {
        // The first blocks have to go through the engine.
        std::thread::sleep(Duration::from_secs(1));
    }

    let mut log = std::io::BufWriter::new(std::fs::File::create(out.join("log.jsonl"))?);
    let [mut heard, mut spoken] = [("out.wav", true), ("in.wav", false)].map(|(f, synthetic)| codec::WavWriter::create(&out.join(f), synthetic));
    let (origin, start) = (ear.end(), clock.now());
    zero.store(start.to_bits(), Relaxed);
    let (mut at, mut next, mut said, mut slow, mut told) = (origin, 0, String::new(), 0.0, f64::MIN);
    loop {
        let now = clock.now() - start;
        while let Some((t, words)) = later.get(next).filter(|c| c.0 <= now) {
            if words[0] == "end" {
                break;
            }
            run(words)?;
            writeln!(log, r#"{{"t":{now:.3},"planned":{t},"did":"{}"}}"#, words.join(" "))?;
            next += 1;
        }
        let end = ear.end();
        let mut new = vec![0.0f32; (end - at) as usize];
        ear.read(at, &mut new);
        heard.as_mut().map_err(|e| e.to_string())?.write(&new).map_err(|e| e.to_string())?;
        for (i, x) in new.iter_mut().enumerate() {
            *x = microphone(&lines, (at - origin + i as u64) as f64 / 48_000.0);
        }
        spoken.as_mut().map_err(|e| e.to_string())?.write(&new).map_err(|e| e.to_string())?;
        at = end;

        let (s, misses) = (core.state(), core.meters().misses());
        let new = picture(&s, misses);
        if new != said || now - told >= 1.0 {
            let (held, most, cpu, work) = usage();
            writeln!(log, r#"{{"t":{now:.3},{new},"load":{},"mb":{held},"most":{most},"cpu":{cpu:.2},"work":{work:.2},"average":{:.1},"slow":{slow:.3}}}"#, s.live.load, load_average())?;
            (said, told, slow) = (new, now, 0.0);
        }
        if later.get(next).is_some_and(|c| c.1[0] == "end" && now >= c.0) || next == later.len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        // How late this loop comes back is how busy the computer is with others.
        slow = f64::max(slow, clock.now() - start - now - 0.005);
    }
    log.flush()?;
    let s = core.state();
    println!("{:.0} s, {}, load {} %, memory {} MB, load average {:.1}", clock.now() - start, picture(&s, core.meters().misses()), s.live.load, usage().0, load_average());
    if let Ok(keep) = std::env::var("KEEP") {
        // Takes and converted files.
        let _ = std::process::Command::new("cp").arg("-R").arg(folder.path()).arg(keep).status();
    }
    drop(core);
    for w in [heard, spoken] {
        w.and_then(|w| w.finish()).map_err(|e| e.to_string())?;
    }
    voice_changer::platform::leave(0)
}
