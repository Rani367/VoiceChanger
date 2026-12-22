//! The sign in the menu bar or tray, and its small menu. [`Tray`] is what it shows, [`Tray::menu`] what
//! the menu says; only [`Shown`] talks to the system.

use super::{
    NAME, Outlet, Window,
    glyph::{self, Hears, Ink},
    os,
};
use std::sync::{Arc, Mutex};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use vc_core::{
    Command, State,
    state::Silent,
};
use vc_ui::color::{hue_of_pitch, pitch_of_hz};
use crate::{screens::stage::hear_myself, words};
use vc_voice::VoiceId;

/// Id of "Quit" in the menu bar of the Mac, which is not part of the small menu.
pub const QUIT: &str = "quit";
/// Voices in the menu, at most.
const VOICES: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tray {
    pub hears: Hears,
    /// One sentence about what others hear.
    pub headline: String,
    pub hearing_myself: bool,
    /// "Speak as me" is on, also while nothing goes out.
    pub as_me: bool,
    pub on: bool,
    pub muted: bool,
    /// Favourites, then the voices used last. The flag marks the chosen one.
    pub voices: Vec<(VoiceId, String, bool)>,
    /// Of the chosen voice, whole degrees.
    pub hue: Option<i32>,
}

impl Tray {
    /// `headline` is the sentence of the main window, so that both say the same.
    pub fn of(s: &State, headline: String) -> Self {
        let chosen = s.sound.as_ref().map(|x| &x.voice);
        let find = |id: &VoiceId| s.library.voices.iter().find(|v| v.info.id == *id);
        let mut ids: Vec<&VoiceId> = Vec::new();
        for id in chosen.into_iter().chain(s.library.favourites.iter()).chain(s.library.recents.iter()) {
            if !ids.contains(&id) && ids.len() < VOICES {
                ids.push(id);
            }
        }
        let mut voices: Vec<_> = ids.into_iter().filter_map(find).map(|v| (v.info.id.clone(), v.info.name.clone(), Some(&v.info.id) == chosen)).collect();
        // By name, so that they do not change places when another one is chosen.
        voices.sort_by(|a, b| a.1.cmp(&b.1));
        let l = &s.live;
        let hears = match l.silent {
            _ if words::real_voice(s) => Hears::Real,
            Some(Silent::Muted) => Hears::Muted,
            None if l.on && s.reading.is_none() => Hears::Voice,
            _ => Hears::Nothing,
        };
        Self {
            hears, headline, hearing_myself: hear_myself(s) == Command::HearMyself { on: false, anyway: false }, as_me: l.as_me, on: l.on, muted: l.muted, voices,
            hue: chosen.and_then(find).map(|v| hue_of_pitch(pitch_of_hz(v.info.pitch.median)) as i32),
        }
    }

    pub fn menu(&self) -> Vec<Item> {
        let act = |text: &str, c| Item::Act(text.into(), None, Act::Core(c));
        let mut m = vec![Item::Text(self.headline.clone()), Item::Line];
        if self.on || !self.voices.is_empty() {
            m.push(act(if self.on { "Stop" } else { "Start" }, Command::Power(!self.on)));
        }
        if self.on {
            m.push(act(if self.muted { "Unmute" } else { "Mute" }, Command::Mute(!self.muted)));
            m.push(act(if self.hearing_myself { "Stop hearing myself" } else { "Hear myself" }, Command::HearMyself { on: !self.hearing_myself, anyway: false }));
            // Going back to the voice is always one click away. The other direction is not offered here,
            // where a slip of the hand would let everybody hear the real voice.
            if self.as_me {
                m.push(act("Stop speaking as me", Command::SpeakAsMe(false)));
            }
        }
        m.push(Item::Line);
        if !self.voices.is_empty() {
            m.extend(self.voices.iter().map(|(id, name, on)| Item::Act(name.clone(), Some(*on), Act::Core(Command::Choose(id.clone())))));
            m.push(Item::Line);
        }
        m.push(Item::Act(format!("Open {NAME}"), None, Act::Window(Window::Show)));
        m.push(Item::Act(format!("Quit {NAME}"), None, Act::Window(Window::Quit)));
        m
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text(String),
    Line,
    /// Words, a check mark for one of several, and what happens.
    Act(String, Option<bool>, Act),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Core(Command),
    Window(Window),
}

/// The real thing. Lives on the main thread.
pub struct Shown {
    icon: Option<TrayIcon>,
    now: Option<Tray>,
    /// What the items of the menu do, by their number.
    acts: Arc<Mutex<Vec<Act>>>,
}

impl Shown {
    pub fn new(out: Arc<Outlet>) -> Self {
        let acts = Arc::new(Mutex::new(Vec::new()));
        let (find, menu) = (acts.clone(), out.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            let id = e.id().as_ref();
            let act = id.parse::<usize>().ok().and_then(|i| find.lock().unwrap_or_else(|e| e.into_inner()).get(i).cloned());
            match act.or_else(|| (id == QUIT).then_some(Act::Window(Window::Quit))) {
                Some(Act::Core(c)) => menu.core(c),
                Some(Act::Window(w)) => menu.window(w),
                None => {}
            }
        })));
        // On Windows a click opens the program and the other button the menu. On a Mac both open the menu.
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e
                && cfg!(windows)
            {
                out.window(Window::Show);
            }
        }));
        Self { icon: None, now: None, acts }
    }

    pub fn set(&mut self, t: &Tray) {
        if self.now.as_ref() == Some(t) {
            return;
        }
        if let Err(e) = self.update(t) {
            log::warn!("the menu bar shows an old state: {e}");
        }
        self.now = Some(t.clone());
    }

    fn update(&mut self, t: &Tray) -> Result<(), Box<dyn std::error::Error>> {
        let mac = cfg!(target_os = "macos");
        let size = os::tray_pixels();
        // The menu bar of a Mac colours the sign itself, light or dark, unless it is a warning.
        let ink = if mac { Ink::Template } else { Ink::Hue(t.hue.unwrap_or(208) as f32) };
        let template = mac && t.hears != Hears::Real;
        let same = self.now.as_ref().is_some_and(|n| (n.hears, n.hue) == (t.hears, t.hue));
        let tip = format!("{NAME}. {}", t.headline);
        let menu = Box::new(self.build(&t.menu())?);
        let icon = match &self.icon {
            Some(i) => {
                i.set_menu(Some(menu));
                i
            }
            None => self.icon.insert(TrayIconBuilder::new().with_id("main").with_menu(menu).with_menu_on_left_click(mac).build()?),
        };
        icon.set_tooltip(Some(tip))?;
        if !same {
            let picture = Some(Icon::from_rgba(glyph::draw(t.hears, ink, size), size, size)?);
            put(icon, picture, template)?;
        }
        Ok(())
    }

    fn build(&self, items: &[Item]) -> Result<Menu, tray_icon::menu::Error> {
        let menu = Menu::new();
        let mut acts = Vec::new();
        for i in items {
            let id = acts.len().to_string();
            match i {
                Item::Text(t) => menu.append(&MenuItem::new(label(t), false, None))?,
                Item::Line => menu.append(&PredefinedMenuItem::separator())?,
                Item::Act(t, mark, e) => {
                    match mark {
                        None => menu.append(&MenuItem::with_id(id, label(t), true, None))?,
                        Some(on) => menu.append(&CheckMenuItem::with_id(id, label(t), true, *on, None))?,
                    }
                    acts.push(e.clone());
                }
            }
        }
        *self.acts.lock().unwrap_or_else(|e| e.into_inner()) = acts;
        Ok(menu)
    }
}

#[cfg(target_os = "macos")]
fn put(icon: &TrayIcon, picture: Option<Icon>, template: bool) -> tray_icon::Result<()> {
    if template { icon.set_icon_templated(picture) } else { icon.set_icon(picture) }
}
#[cfg(not(target_os = "macos"))]
fn put(icon: &TrayIcon, picture: Option<Icon>, _: bool) -> tray_icon::Result<()> {
    icon.set_icon(picture)
}

/// A single `&` would underline the next letter instead of being shown.
fn label(t: &str) -> String {
    t.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_core::state::Sound;
    use vc_voice::{Studio, mock::MockStudio};

    fn state(edit: impl FnOnce(&mut State)) -> State {
        let voices = MockStudio::default().voices();
        let mut s = State { sound: Some(Sound { voice: voices[2].info.id.clone(), tuning: Default::default() }), ..Default::default() };
        s.library.favourites = vec![voices[0].info.id.clone(), voices[2].info.id.clone()].into();
        s.library.recents = voices.iter().map(|v| v.info.id.clone()).collect::<Vec<_>>().into();
        s.library.voices = voices.to_vec().into();
        edit(&mut s);
        s
    }
    fn texts(t: &Tray) -> Vec<String> {
        t.menu().into_iter().filter_map(|i| if let Item::Act(t, ..) = i { Some(t) } else { None }).collect()
    }

    #[test]
    fn the_sign_tells_what_others_hear() {
        let of = |edit: fn(&mut State)| Tray::of(&state(edit), String::new()).hears;
        assert_eq!(of(|_| {}), Hears::Nothing);
        assert_eq!(of(|s| s.live.on = true), Hears::Voice);
        assert_eq!(of(|s| (s.live.on, s.live.silent) = (true, Some(Silent::Muted))), Hears::Muted);
        assert_eq!(of(|s| (s.live.on, s.live.as_me) = (true, true)), Hears::Real);
        // Muted counts more than "speak as me", and trouble means that nobody hears anything.
        assert_eq!(of(|s| (s.live.on, s.live.as_me, s.live.silent) = (true, true, Some(Silent::Muted))), Hears::Muted);
        assert_eq!(of(|s| (s.live.on, s.live.silent) = (true, Some(Silent::NoMicrophone))), Hears::Nothing);
    }

    #[test]
    fn menus() {
        let off = Tray::of(&state(|_| {}), "Others hear nothing yet.".into());
        assert_eq!(off.menu()[0], Item::Text("Others hear nothing yet.".into()));
        assert_eq!(off.voices.len(), VOICES);
        assert_eq!(off.voices.iter().filter(|v| v.2).count(), 1);
        assert!(off.menu().contains(&Item::Act("Start".into(), None, Act::Core(Command::Power(true)))));
        assert!(!texts(&off).iter().any(|t| t == "Mute"));
        let on = Tray::of(&state(|s| s.live.on = true), String::new());
        assert_eq!(texts(&on)[..3], ["Stop", "Mute", "Hear myself"]);
        assert_eq!(texts(&on)[3 + VOICES..], ["Open Voice Changer", "Quit Voice Changer"]);
        // Never a way to the real voice, always a way back.
        let to_me = |t: &Tray| t.menu().iter().any(|i| matches!(i, Item::Act(_, _, Act::Core(Command::SpeakAsMe(true)))));
        let real = Tray::of(&state(|s| (s.live.on, s.live.as_me) = (true, true)), String::new());
        assert!(!to_me(&on) && !to_me(&real) && texts(&real).iter().any(|t| t == "Stop speaking as me"));
        let empty = Tray::of(&State::default(), String::new());
        assert_eq!(texts(&empty), ["Open Voice Changer", "Quit Voice Changer"]);
        assert_eq!(label("Salt & Pepper"), "Salt && Pepper");
    }

    #[test]
    fn choosing_a_voice_changes_no_order() {
        let first = Tray::of(&state(|_| {}), String::new());
        let other = first.voices[5].0.clone();
        let second = Tray::of(&state(|s| s.sound = Some(Sound { voice: other, tuning: Default::default() })), String::new());
        let names = |t: &Tray| t.voices.iter().map(|v| v.1.clone()).collect::<Vec<_>>();
        assert_eq!(names(&first), names(&second));
    }
}
