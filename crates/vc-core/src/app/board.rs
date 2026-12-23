//! The soundboard: pads, their sounds, and where they are played.

use super::{App, takes::file_name};
use crate::{
    codec,
    deck::{Deck, Track},
    graph::{ToGraph, board::Shot},
    jobs::{Job, JobError},
    keys::{Binding, HotAction},
    level::{RATE, contour, to_loudness},
    notice::Problem,
    state::Pad,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use vc_dsp::{level::LIVE_LUFS, resample::convert};

#[derive(Default)]
pub(super) struct Sounds {
    audio: HashMap<u32, Arc<[f32]>>,
    /// Uses of each pad in the live graph that have not come back.
    shots: HashMap<u32, usize>,
    /// Pads tried out while nothing is live: only the user hears them.
    decks: HashMap<u32, Deck>,
    /// The pad that was deleted last, with its place and its shortcut. Its file is in the bin.
    gone: Option<(usize, Pad, Option<Binding>)>,
}

/// Pieces of a sound for drawing.
const PIECES: usize = 48;

impl Sounds {
    pub fn busy(&self) -> bool {
        !self.decks.is_empty()
    }
    /// The graph is gone, and what played in it.
    pub fn graph_lost(&mut self) {
        self.shots.clear();
    }
    /// All streams to this output are gone, or all there are.
    pub fn device_lost(&mut self, uid: Option<&str>) {
        self.decks.values_mut().filter(|d| uid.is_none() || d.device() == uid).for_each(|d| d.rest(true));
    }
}

/// A sound with its picture.
type Seen = (Arc<[f32]>, Arc<[[f32; 2]]>);

fn look(x: Vec<f32>) -> Result<Seen, JobError> {
    let c = contour(&x, PIECES);
    Ok((x.into(), c.into()))
}

impl App {
    fn sound_file(&self, id: u32) -> PathBuf {
        self.cfg.data.join("sounds").join(format!("{id}.wav"))
    }

    pub(super) fn load_pads(&mut self, pads: Vec<Pad>) {
        self.state.board.pads = pads.into();
        for id in self.state.board.pads.iter().map(|p| p.id).collect::<Vec<_>>() {
            let path = self.sound_file(id);
            self.spawn("load sound", move |_| look(codec::read(&path, |_| true)?.samples), move |app, r| match r {
                Ok((x, c)) => {
                    app.board.audio.insert(id, x);
                    app.edit_pad(id, |p| p.contour = c);
                }
                Err(_) => app.edit_pad(id, |p| p.broken = true),
            });
        }
    }

    pub(super) fn add_pad(&mut self, source: PathBuf) {
        let name = file_name(&source);
        let title = source.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // The number is taken when the sound is there, so two at once cannot get the same one.
        self.spawn(
            "add sound",
            move |job| {
                let a = codec::read(&source, |p| job.go_on(p))?;
                let mut x = convert(&a.samples, a.rate, RATE);
                to_loudness(&mut x, LIVE_LUFS);
                look(x)
            },
            move |app, r| match r {
                Ok((x, contour)) => app.new_pad(title, x, contour),
                Err(e) => app.raise(Problem::Unusable { name, why: e.to_string() }),
            },
        );
    }

    fn free_pad(&self) -> u32 {
        self.state.board.pads.iter().map(|p| p.id).max().unwrap_or(0) + 1
    }

    fn new_pad(&mut self, name: String, audio: Arc<[f32]>, contour: Arc<[[f32; 2]]>) {
        let id = self.free_pad();
        let pad = Pad { id, name, folder: String::new(), volume: 1.0, looped: false, seconds: audio.len() as f32 / RATE as f32, playing: false, broken: false, plays: 0, contour };
        self.state.board.pads.edit(|l| l.push(pad));
        self.board.audio.insert(id, audio.clone());
        let path = self.sound_file(id);
        self.store(
            "store sound",
            move |_| {
                std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
                Ok(codec::write(&path, &audio, codec::Format::Wav, false)?)
            },
            |app, r: Result<(), JobError>| app.saved_or(r.err()),
        );
    }

    pub(super) fn edit_pad(&mut self, id: u32, f: impl FnOnce(&mut Pad)) {
        self.state.board.pads.edit(|l| l.iter_mut().find(|p| p.id == id).map(f));
    }

    pub(super) fn delete_pad(&mut self, id: u32) {
        let Some(at) = self.state.board.pads.iter().position(|p| p.id == id) else { return };
        self.stop_pads(Some(id));
        let pad = self.state.board.pads.edit(|l| l.remove(at));
        self.board.audio.remove(&id);
        let key = self.state.hotkeys.bindings.iter().find(|b| b.action == HotAction::Pad(id)).cloned();
        self.edit_hotkeys(|h| h.unbind(HotAction::Pad(id)));
        self.board.gone = Some((at, pad, key));
        let (path, bin) = (self.sound_file(id), self.binned());
        // The bin is emptied when the app closes.
        self.store(
            "delete sound",
            move |_| {
                std::fs::create_dir_all(bin.parent().unwrap_or(&bin))?;
                let _ = std::fs::remove_file(&bin);
                Ok(std::fs::rename(path, bin)?)
            },
            |_, _| (),
        );
    }

    fn binned(&self) -> PathBuf {
        self.cfg.data.join("trash").join("sound.wav")
    }

    pub(super) fn restore_pad(&mut self) {
        let Some((at, pad, key)) = self.board.gone.take() else { return };
        // The old number may belong to a newer sound.
        let id = self.free_pad();
        let (from, to) = (self.binned(), self.sound_file(id));
        self.state.board.pads.edit(|l| l.insert(at.min(l.len()), Pad { id, playing: false, plays: 0, ..pad }));
        if let Some(b) = key {
            self.edit_hotkeys(|h| _ = h.bind(Binding { action: HotAction::Pad(id), ..b }, cfg!(target_os = "macos")));
        }
        let work = move |_: &Job| {
            std::fs::rename(from, &to)?;
            look(codec::read(&to, |_| true)?.samples)
        };
        self.store("restore sound", work, move |app, r| match r {
            Ok((x, _)) => _ = app.board.audio.insert(id, x),
            Err(_) => app.edit_pad(id, |p| p.broken = true),
        });
    }

    pub(super) fn move_pad(&mut self, id: u32, to: usize) {
        self.state.board.pads.edit(|l| {
            if let Some(at) = l.iter().position(|p| p.id == id) {
                let p = l.remove(at);
                l.insert(to.min(l.len()), p);
            }
        });
    }

    pub(super) fn play_pad(&mut self, id: u32) {
        let Some(pad) = self.state.board.pads.iter().find(|p| p.id == id).cloned() else { return };
        let Some(audio) = self.board.audio.get(&id).cloned() else {
            if pad.broken {
                self.raise(Problem::Unusable { name: pad.name, why: "Its sound file is gone. Add it again.".into() });
            }
            return;
        };
        self.edit_pad(id, |p| p.plays = p.plays.wrapping_add(1));
        // Squared: a slider in the middle sounds half as loud.
        let gain = pad.volume * pad.volume;
        if self.state.live.on && self.live.flows() {
            if self.live.link.to.try_send(ToGraph::Play(Shot { pad: id, audio, gain, looped: pad.looped })).is_ok() {
                *self.board.shots.entry(id).or_default() += 1;
            }
        } else {
            let uid = match self.devices.listening(&self.state.devices.headphones) {
                Ok(d) => d.uid.clone(),
                Err(why) => return self.raise(Problem::CannotDo(why)),
            };
            let mut d = Deck::new(None);
            d.load(0, Track::as_is(audio));
            d.set_looping(pad.looped);
            d.set_volume(gain * self.state.board.volumes.me);
            match d.play(&*self.cfg.backend, &uid, 0) {
                Ok(()) => _ = self.board.decks.insert(id, d),
                Err(e) => self.raise(Problem::CannotDo(format!("Sound cannot be played: {e}"))),
            }
        }
        self.show_playing();
    }

    pub(super) fn stop_pads(&mut self, id: Option<u32>) {
        if self.live.is_running() {
            let _ = self.live.link.to.try_send(ToGraph::Stop(id));
        }
        self.board.decks.iter().filter(|(k, _)| id.is_none_or(|i| i == **k)).for_each(|(_, d)| d.pause());
    }

    pub(super) fn shot_ended(&mut self, id: u32) {
        if let Some(n) = self.board.shots.get_mut(&id) {
            *n = n.saturating_sub(1);
        }
    }

    fn show_playing(&mut self) {
        let (b, live) = (&self.board, self.live.flows());
        self.state.board.out = live && b.shots.values().any(|n| *n > 0);
        let plays = |id: u32| (live && b.shots.get(&id).is_some_and(|n| *n > 0)) || b.decks.get(&id).is_some_and(|d| d.playing());
        if self.state.board.pads.iter().any(|p| p.playing != plays(p.id)) {
            self.state.board.pads.edit(|l| l.iter_mut().for_each(|p| p.playing = plays(p.id)));
        }
    }

    pub(super) fn step_board(&mut self) {
        let output = self.devices.listening(&self.state.devices.headphones).ok().map(|d| d.uid.clone());
        for d in self.board.decks.values_mut() {
            // One that fails ends.
            let _ = d.look_after(&*self.cfg.backend, output.as_deref());
        }
        self.board.decks.retain(|_, d| d.device().is_some());
        self.show_playing();
    }
}
