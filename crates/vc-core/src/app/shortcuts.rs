//! What global shortcuts do.

use super::App;
use crate::{
    command::Command,
    keys::{Binding, HotAction, HotMode, Hotkeys, KeyProblem},
    notice::Problem,
    state::Hear,
};
use std::sync::Arc;

const MAC: bool = cfg!(target_os = "macos");

impl App {
    pub(super) fn edit_hotkeys(&mut self, f: impl FnOnce(&mut Hotkeys)) {
        f(Arc::make_mut(&mut self.state.hotkeys));
        self.release_lost();
    }

    /// A key that is down while its shortcut changes may never be reported as released. Nobody must be
    /// stuck with "speak as me".
    fn release_lost(&mut self) {
        let h = self.state.hotkeys.clone();
        let lost = |a: &HotAction| !(h.enabled && h.bindings.iter().any(|b| b.action == *a && b.mode == HotMode::Hold));
        for a in self.held.extract_if(.., |a| lost(a)).collect::<Vec<_>>() {
            self.switch(a, true, false);
        }
    }

    pub(super) fn bind(&mut self, b: Binding) {
        let chord = b.chord.label(MAC);
        if let Err(p) = Arc::make_mut(&mut self.state.hotkeys).bind(b, MAC) {
            let with = match p {
                KeyProblem::TakenBy(a) => self.action_name(a),
                KeyProblem::Reserved(why) => format!("{chord} means {why}"),
                KeyProblem::NeedsModifier => format!("{chord} alone is needed for typing"),
            };
            self.raise(Problem::ShortcutTaken { with });
        }
        self.release_lost();
    }

    fn action_name(&self, a: HotAction) -> String {
        match a {
            HotAction::Power => "Voice on or off".into(),
            HotAction::Mute => "Mute".into(),
            HotAction::HearMyself => "Hear myself".into(),
            HotAction::SpeakAsMe => "Speak as me".into(),
            HotAction::StopSounds => "Stop all sounds".into(),
            HotAction::SaveLast30 => "Save the last 30 seconds".into(),
            HotAction::Favourite(n) => format!("Favourite {n}"),
            HotAction::Pad(id) => self.state.board.pads.iter().find(|p| p.id == id).map_or("A sound".into(), |p| p.name.clone()),
            HotAction::Preset(id) => self.state.presets.iter().find(|p| p.id == id).map_or("A preset".into(), |p| p.name.clone()),
        }
    }

    pub(super) fn hotkey(&mut self, action: HotAction, pressed: bool) {
        if !pressed {
            if let Some(i) = self.held.iter().position(|a| *a == action) {
                self.held.remove(i);
                self.switch(action, true, false);
            }
            return;
        }
        let Some(b) = self.state.hotkeys.bindings.iter().find(|b| b.action == action).filter(|_| self.state.hotkeys.enabled) else { return };
        let hold = b.mode == HotMode::Hold;
        if hold && !self.held.contains(&action) {
            self.held.push(action);
        }
        self.switch(action, hold, true);
    }

    fn switch(&mut self, action: HotAction, hold: bool, pressed: bool) {
        let l = &self.state.live;
        // Held: on while the key is down. Pressed: the other way round from now.
        let switch = |now: bool| if hold { pressed } else { !now };
        let c = match action {
            HotAction::Power => Command::Power(switch(l.on)),
            HotAction::Mute => Command::Mute(switch(l.muted)),
            HotAction::HearMyself => Command::HearMyself { on: switch(!matches!(l.hear, Hear::Off | Hear::Blocked(_))), anyway: false },
            HotAction::SpeakAsMe => Command::SpeakAsMe(switch(l.as_me)),
            HotAction::StopSounds if pressed => Command::StopSounds,
            HotAction::SaveLast30 if pressed => Command::SaveLast30,
            HotAction::Favourite(n) if pressed => match self.state.library.favourites.get((n as usize).wrapping_sub(1)) {
                Some(v) => Command::Choose(v.clone()),
                None => return,
            },
            HotAction::Preset(id) if pressed => Command::UsePreset(id),
            HotAction::Pad(id) => if pressed { Command::PlayPad(id) } else { Command::StopPad(id) },
            _ => return,
        };
        self.run(c);
    }
}
