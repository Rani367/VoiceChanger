//! Files, takes and copies of voices with the real engines, through the whole core, as the studio does it. Nothing is
//! heard and no microphone is opened: a recording stands in for it where one is needed.
//!
//! ```text
//! cargo run --release -p voice-changer --example convert -- OUT A.wav B.wav [--voice Serenade,Solstice] [--way natural|live|both]
//!     [--pitch 3] [--expression 0.5]    the user's own changes
//!     [--speaking C.wav]                a live voice speaks all the time: how many of its blocks are missing, before,
//!                                       meanwhile and afterwards
//!     [--alone 20]                      seconds of the live voice alone, before and after
//!     [--copy D.wav]                    first makes a copy of whoever speaks there and uses it as the voice
//!     [--stop 0.2]                      stops making the copy at this share, and makes it again
//!     [--take yes]                      as a take that is tried in the voices, instead of files
//!     [--idle 70]                       waits so long afterwards, to see the memory go
//! ```

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime},
};
use vc_audio::{Backend, NativeBackend, synthetic::{SYNTHETIC_MIC_UID, Synthetic}};
use vc_core::{
    Command::*, Config, Core, Fact, Permission, State, codec,
    state::{Choice, CloneStage, Export, Progress, Sound, Tuning, Way, Whose},
    store::Scratch,
};
use vc_voice::{NeuralStudio, Quality, Studio, runtime::Places};

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

/// Megabytes that this program holds now, and the most it ever held.
fn memory() -> [u64; 2] {
    #[cfg(target_os = "macos")]
    // SAFETY: the structure belongs to the flavour that is asked for.
    unsafe {
        let mut i: libc::rusage_info_v4 = std::mem::zeroed();
        libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut i).cast());
        [i.ri_phys_footprint >> 20, i.ri_lifetime_max_phys_footprint >> 20]
    }
    #[cfg(not(target_os = "macos"))]
    [0, 0]
}

fn load() -> String {
    #[cfg(target_os = "macos")]
    {
        let mut l = [0.0f64];
        // SAFETY: writes one number into the array.
        if unsafe { libc::getloadavg(l.as_mut_ptr(), 1) } == 1 {
            return format!("load average {:.1}", l[0]);
        }
    }
    "load unknown".into()
}

fn speech(p: &str) -> Fallible<Vec<f32>> {
    let a = codec::read(&PathBuf::from(p), |_| true).map_err(|e| format!("{p}: {e}"))?;
    Ok(vc_dsp::resample::convert(&a.samples, a.rate, 48_000))
}

struct Watch {
    core: Core,
    began: Instant,
    said: String,
}

impl Watch {
    fn say(&mut self, line: String) {
        if line != self.said {
            let [now, most] = memory();
            println!("{:7.2} s  {line}  ({now} MB, at most {most}, {})", self.began.elapsed().as_secs_f32(), load());
            self.said = line;
        }
    }
    /// Shows `line` whenever it changes, until it is `None`.
    fn until(&mut self, line: impl Fn(&State) -> Option<String>) {
        while let Some(l) = line(&self.core.state()) {
            self.say(l);
            if let Some(CloneStage::Refused(why)) = self.core.state().cloning.as_ref().map(|c| &c.stage) {
                println!("refused: {why}");
                std::process::exit(1);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    /// Blocks of the live voice that were not ready in time.
    fn missing(&self, seconds: f64) -> u64 {
        let before = self.core.meters().misses();
        std::thread::sleep(Duration::from_secs_f64(seconds));
        self.core.meters().misses() - before
    }
}

fn main() -> Fallible<()> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let options: HashMap<&str, &str> = words.windows(2).filter_map(|w| Some((w[0].strip_prefix("--")?, w[1].as_str()))).collect();
    let plain: Vec<&String> = words.iter().enumerate().filter(|(i, w)| !w.starts_with("--") && (*i == 0 || !words[i - 1].starts_with("--"))).map(|(_, w)| w).collect();
    let (out, files) = plain.split_first().ok_or("name a folder and some recordings")?;
    let number = |k: &str| options.get(k).map_or(Ok(0.0), |v| v.parse::<f32>());
    let tuning = Tuning { offset: number("pitch")?, expression: number("expression")?, ..Default::default() };
    let ways: &[Way] = match options.get("way") {
        Some(&"live") => &[Way::AsLive],
        Some(&"both") => &[Way::Natural, Way::AsLive],
        _ => &[Way::Natural],
    };

    let who = options.get("speaking").or(options.get("copy")).map(|p| speech(p)).transpose()?.unwrap_or_default();
    // Says nothing until it is asked to, then speaks from the start: once for a copy, otherwise again and again.
    let once = !options.contains_key("speaking");
    let (speaks, since) = (Arc::new(AtomicBool::new(options.contains_key("speaking"))), Arc::new(AtomicU64::new(f64::MAX.to_bits())));
    let (s, from) = (speaks.clone(), since.clone());
    let signal = move |t: f64| {
        // A quiet room. Exact zeros would mean that the microphone is dead.
        let room = ((t * 91_457.3).sin() * 43_758.547).fract() as f32 * 2e-4;
        if !s.load(Relaxed) || who.is_empty() {
            return room;
        }
        let start = f64::from_bits(from.load(Relaxed)).min(t);
        from.store(start.to_bits(), Relaxed);
        let at = ((t - start) * 48_000.0) as usize;
        room + if once { who.get(at).copied().unwrap_or(0.0) } else { who[at % who.len()] }
    };
    let studio = Arc::new(NeuralStudio::open(Places::of_project()?, voice_changer::platform::compute_thread)?);
    let voices = studio.voices();
    let find = |n: &str| voices.iter().find(|v| v.info.name.eq_ignore_ascii_case(n)).map(|v| (v.info.name.clone(), v.info.id.clone())).ok_or(format!("no voice called {n}"));
    let mut chosen: Vec<_> = options.get("voice").unwrap_or(&"Serenade").split(',').map(find).collect::<Result<_, _>>()?;

    let folder = Scratch::new("convert");
    let native = NativeBackend::new();
    let _ = native.now();
    let core = Core::start(Config { backend: Arc::new(Synthetic::new(native, 0.0, Arc::new(signal), None)), studio, clock: Arc::new(SystemTime::now), data: folder.path().to_path_buf(), wake: Arc::new(|| ()) });
    let mut w = Watch { core, began: Instant::now(), said: String::new() };
    w.core.send(FinishFirstRun);
    w.core.send(SetQuality(Some(Quality::Best)));
    w.core.send(SetExport(Export { folder: Some(std::path::absolute(out)?), ..Default::default() }));
    w.core.send(Tell(Fact::Microphone(Permission::Granted)));
    w.core.send(Microphone(Choice::Device { uid: SYNTHETIC_MIC_UID.into(), name: "Synthetic microphone".into() }));

    if let Some(from) = options.get("copy") {
        w.core.send(CloneStart { name: "Copy".into(), whose: Whose::Mine });
        std::thread::sleep(Duration::from_millis(700));
        speaks.store(true, Relaxed);
        w.until(|s| s.cloning.as_ref().filter(|c| matches!(c.stage, CloneStage::Consent { .. })).map(|_| "reading the sentence".into()));
        w.core.send(CloneAddFile(from.into()));
        std::thread::sleep(Duration::from_secs(2));
        w.core.send(CloneFinish);
        w.until(|s| s.cloning.as_ref().filter(|c| c.stage != CloneStage::Making).map(|c| format!("{:?}, {} s of speech", c.stage, c.speech)));
        if let Some(share) = options.get("stop") {
            let share: f32 = share.parse()?;
            w.until(|s| s.cloning.as_ref().filter(|c| c.made < share).map(|_| "making the voice, to stop it".into()));
            w.core.send(CloneStop);
            w.core.send(CloneFinish);
            // The second one waits until the first has really ended.
            w.until(|s| s.cloning.as_ref().filter(|c| c.made == 0.0 || c.made >= share).map(|_| "stopped, and begun again".into()));
        }
        w.until(|s| s.cloning.as_ref().filter(|c| c.stage == CloneStage::Making).map(|c| format!("making the voice, {:3.0} %", 20.0 * (5.0 * c.made).floor())));
        w.say(format!("{:?}", w.core.state().cloning));
        chosen = vec![("Copy".into(), w.core.state().library.voices.last().ok_or("no voices")?.info.id.clone())];
    }
    let alone = options.get("alone").map_or(Ok(20.0), |v| v.parse::<f64>())?;
    if options.contains_key("speaking") {
        let v = find("Solstice")?.1;
        w.core.send(Choose(v.clone()));
        w.core.send(HearMyself { on: true, anyway: true });
        w.core.send(Power(true));
        w.until(|s| (s.live.voice.as_ref() != Some(&v)).then(|| "the live voice gets ready".into()));
        // It may first find out how much time it needs here.
        w.missing(10.0);
        let missing = w.missing(alone);
        w.say(format!("the live voice alone: {missing} blocks missing in {alone:.0} s, load {} %, step {}", w.core.state().live.load, w.core.state().live.step));
    }

    let (before, t) = (w.core.meters().misses(), Instant::now());
    let paths: Vec<PathBuf> = files.iter().map(std::path::absolute).collect::<Result<_, _>>()?;
    if options.contains_key("take") {
        for p in &paths {
            let n = w.core.state().takes.len();
            w.core.send(AddTake(p.clone()));
            w.until(|s| (s.takes.len() == n).then(|| "opening".into()));
            let id = w.core.state().takes[0].id.clone();
            for way in ways {
                w.core.send(SetWay(*way));
                chosen.iter().for_each(|(_, v)| w.core.send(Revoice(id.clone(), Sound { voice: v.clone(), tuning: tuning.clone() })));
            }
            std::thread::sleep(Duration::from_millis(300));
            w.until(|s| {
                let done = |p: &Progress| matches!(p, Progress::Done | Progress::Failed(_));
                let all = &s.takes[0].versions;
                (!all.iter().all(|v| done(&v.progress))).then(|| format!("take: {} of {} versions", all.iter().filter(|v| done(&v.progress)).count(), all.len()))
            });
        }
    } else {
        for way in ways {
            w.core.send(SetWay(*way));
            for (_, v) in &chosen {
                w.core.send(ConvertFiles(paths.clone(), Sound { voice: v.clone(), tuning: tuning.clone() }, codec::Format::Wav));
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        w.until(|s| {
            let done = s.files.iter().filter(|f| matches!(f.progress, Progress::Done | Progress::Failed(_))).count();
            (done < s.files.len()).then(|| format!("files: {done} of {}", s.files.len()))
        });
    }
    let took = t.elapsed().as_secs_f64();
    w.say(format!("converted in {took:.1} s"));
    if options.contains_key("speaking") {
        let (missing, s) = (w.core.meters().misses() - before, w.core.state());
        w.say(format!("the live voice meanwhile: {missing} blocks missing in {took:.0} s, load {} %, step {}, notices {:?}", s.live.load, s.live.step, s.notices.iter().map(|n| n.problem.title()).collect::<Vec<_>>()));
        let missing = w.missing(alone);
        w.say(format!("and afterwards: {missing} blocks missing in {alone:.0} s"));
    }
    for f in w.core.state().files.iter() {
        println!("{:?} {:?} {} -> {}", f.progress, f.way, f.source.display(), f.result.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
    }
    let (idle, t) = (number("idle")? as u64, Instant::now());
    // The start-up test comes in the first quiet moment.
    let rest = |s: &State| format!("at rest for {} s{}", t.elapsed().as_secs() / 10 * 10, if s.quality.measuring { ", and the computer is measured" } else { "" });
    w.until(|s| (t.elapsed().as_secs() < idle).then(|| rest(s)));
    Ok(())
}
