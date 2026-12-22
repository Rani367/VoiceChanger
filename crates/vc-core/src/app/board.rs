//! The soundboard: pads, their sounds, and where they are played.

use super::{App, takes::file_name};
use crate::{
    codec,
    deck::{Deck, Track},
    graph::{ToGraph, board::Shot},
    jobs::JobError,
    level::{RATE, to_loudness},
    notice::Problem,
    state::Pad,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use vc_audio::Direction;
use vc_dsp::{level::LIVE_LUFS, resample::convert};

#[derive(Default)]
pub(super) struct Sounds {
    audio: HashMap<u32, Arc<[f32]>>,
    /// Uses of each pad in the live graph that have not come back.
    shots: HashMap<u32, usize>,
    /// Pads tried out while nothing is live: only the user hears them.
    decks: HashMap<u32, Deck>,
}

impl Sounds {
    pub fn busy(&self) -> bool {
        !self.decks.is_empty()
    }
}

impl App {
    fn sound_file(&self, id: u32) -> PathBuf {
        self.cfg.data.join("sounds").join(format!("{id}.wav"))
    }

    pub(super) fn load_pads(&mut self, pads: Vec<Pad>) {
        self.state.board.pads = pads.into();
        for id in self.state.board.pads.iter().map(|p| p.id).collect::<Vec<_>>() {
            let path = self.sound_file(id);
            self.spawn("load sound", move |_| Ok(codec::read(&path, |_| true)?.samples), move |app, r| match r {
                Ok(x) => _ = app.board.audio.insert(id, x.into()),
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
                Ok(x)
            },
            move |app, r| match r {
                Ok(x) => app.new_pad(title, x),
                Err(e) => app.raise(Problem::Unusable { name, why: e.to_string() }),
            },
        );
    }

    fn new_pad(&mut self, name: String, x: Vec<f32>) {
        let id = self.state.board.pads.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let audio: Arc<[f32]> = x.into();
        let pad = Pad { id, name, folder: String::new(), volume: 1.0, looped: false, seconds: audio.len() as f32 / RATE as f32, playing: false, broken: false };
        self.state.board.pads.edit(|l| l.push(pad));
        self.board.audio.insert(id, audio.clone());
        let path = self.sound_file(id);
        self.spawn(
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
        self.stop_pads(Some(id));
        self.state.board.pads.edit(|l| l.retain(|p| p.id != id));
        self.board.audio.remove(&id);
        self.edit_hotkeys(|h| h.unbind(crate::keys::HotAction::Pad(id)));
        let path = self.sound_file(id);
        self.spawn("delete sound", move |_| Ok(std::fs::remove_file(path)?), |_, _| ());
    }

    pub(super) fn play_pad(&mut self, id: u32) {
        let Some(pad) = self.state.board.pads.iter().find(|p| p.id == id).cloned() else { return };
        let Some(audio) = self.board.audio.get(&id).cloned() else {
            if pad.broken {
                self.raise(Problem::Unusable { name: pad.name, why: "Its sound file is gone. Add it again.".into() });
            }
            return;
        };
        // Squared: a slider in the middle sounds half as loud.
        let gain = pad.volume * pad.volume;
        if self.state.live.on && self.live.is_running() {
            if self.live.link.to.try_send(ToGraph::Play(Shot { pad: id, audio, gain, looped: pad.looped })).is_ok() {
                *self.board.shots.entry(id).or_default() += 1;
            }
        } else if let Some(uid) = self.devices.behind(&self.state.devices.headphones, Direction::Output).map(|d| d.uid.clone()) {
            let mut d = Deck::new(None);
            d.load(0, Track::as_is(audio));
            d.set_looping(pad.looped);
            d.set_volume(gain * self.state.board.volumes.me);
            match d.play(&*self.cfg.backend, &uid, 0) {
                Ok(()) => _ = self.board.decks.insert(id, d),
                Err(e) => self.raise(Problem::OutputFailed(format!("The system reported: {e}."))),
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
        let (b, live) = (&self.board, self.live.is_running());
        let plays = |id: u32| (live && b.shots.get(&id).is_some_and(|n| *n > 0)) || b.decks.get(&id).is_some_and(|d| d.playing());
        if self.state.board.pads.iter().any(|p| p.playing != plays(p.id)) {
            self.state.board.pads.edit(|l| l.iter_mut().for_each(|p| p.playing = plays(p.id)));
        }
    }

    pub(super) fn step_board(&mut self) {
        self.board.decks.values_mut().for_each(|d| d.rest(false));
        self.board.decks.retain(|_, d| d.device().is_some());
        self.show_playing();
    }
}
