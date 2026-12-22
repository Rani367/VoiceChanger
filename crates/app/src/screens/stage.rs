//! The stage: the living form of the voice, its name, and the controls of the live path. The form
//! is one thing for the whole window. It travels here from a card, and into the dock when another
//! place is open.

use super::{Cx, Place};
use crate::{
    art::{Art, traits},
    widgets::{Hold, swap_text, trouble},
    words,
};
use std::collections::HashMap;
use vc_core::{Command, Core, Meters, State, state::{Hear, MicSetup, Silent}};
use vc_ui::{
    color::Lch,
    input::Cursor,
    motion::SpringN,
    prelude::*,
    voice::{LOOK, Look, Pose, Traits, VoiceArt, look},
};
use vc_voice::VoiceId;

/// Kneading one form into another, and the colours of the window with it.
const MORPH: Motion = Motion::new(0.55, 1.0).eps(0.0008);
const FLY: Motion = Motion::new(0.62, 0.80).px();
/// The form is at rest this long after the last change, seconds.
const RESTLESS: f64 = 2.0;
/// Something has to be wrong for this long before the stage says so, seconds.
const PATIENCE: f64 = 0.3;
/// Looks per second at a silent microphone. Nothing is drawn faster than that until somebody speaks.
const LISTEN: f64 = 15.0;

/// A form on the stage, on its way there, or on its way back to its card.
struct Body {
    voice: Option<VoiceId>,
    seed: u32,
    look: SpringN<LOOK>,
    /// Centre and radius in the window.
    at: SpringN<3>,
    there: SpringN<1>,
    /// `Some`: on its way out, and it holds still: its picture is made once and only moved.
    leaving: Option<Pose>,
}

/// Where the current form belongs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub center: Vec2,
    pub radius: f32,
}

#[derive(Default)]
pub struct Stage {
    bodies: Vec<Body>,
    /// Where the cards of voices were drawn last, by the grid.
    pub homes: HashMap<VoiceId, Rect>,
    pose: Pose,
    kick: f32,
    /// When something changed last.
    awake: f64,
    frame: u64,
    speak: Hold,
    compare: Hold,
    title: Option<(usize, String, Option<String>)>,
    /// The last picture the name was in.
    named: u64,
    /// The trouble that is there now, by its number, and since when.
    trouble: Option<(u64, f64)>,
    /// How far the colour has drained because the real voice is audible, 0..1, and how loud it is.
    pub bare: f32,
    pub loud: f32,
    pub mic: f32,
}

/// Loudness as the eye wants it: a whisper shows, a shout does not run away.
pub fn loudness(db: f32) -> f32 {
    ((db + 52.0) / 38.0).clamp(0.0, 1.1).powf(1.3)
}

/// The same body without any colour: you, not a voice.
pub fn bare(l: Look) -> Look {
    Look {
        body: Lch(0.66, 0.0, l.body.2),
        light: Lch(0.97, 0.0, l.light.2),
        deep: Lch(0.36, 0.0, l.deep.2),
        room: Lch(0.235, 0.0, l.room.2),
        accent: Lch(0.96, 0.0, l.accent.2),
        ..l
    }
}

/// Muted: the light inside is out.
fn asleep(l: Look) -> Look {
    let dim = |c: Lch, k: f32| Lch(c.0 * k, c.1 * 0.45, c.2);
    Look { body: dim(l.body, 0.72), light: dim(l.light, 0.66), deep: dim(l.deep, 0.8), gloss: l.gloss * 0.35, ..l }
}

/// Before the first voice is picked: a pebble that waits for its colour.
fn nobody() -> Look {
    let l = look(&Traits { hz: 165.0, breath: 0.5, grit: 0.0, bright: 0.4 }, 5, 0.0);
    let dim = |c: Lch, k: f32| Lch(c.0 * k, c.1 * 0.35, c.2);
    Look { body: dim(l.body, 0.75), light: dim(l.light, 0.8), deep: dim(l.deep, 0.8), room: Lch(0.18, 0.018, 220.0), gloss: 0.2, ..l }
}

/// The chosen voice as it should look now, and the seed of its portrait.
fn wanted(s: &State, art: &Art) -> (Look, u32) {
    let chosen = s.sound.as_ref().and_then(|x| Some((x, art.voice(&x.voice)?, art.form(&x.voice)?.seed)));
    let Some((sound, voice, seed)) = chosen else { return (nobody(), 5) };
    let (t, l) = (&sound.tuning, &s.live);
    let own = look(&traits(&voice.info, [t.shape.breath, t.shape.grit, t.shape.brightness]), seed, t.offset);
    let own = if l.on && l.as_me {
        bare(own)
    } else if l.on && matches!(l.silent, Some(Silent::Muted | Silent::NoMicrophone | Silent::DeadMicrophone | Silent::Fault)) {
        asleep(own)
    } else {
        own
    };
    (own, seed)
}

impl Stage {
    /// Moves everything on by one frame and gives the window its colours. `home` is false while the
    /// cards cannot be seen.
    pub fn step(&mut self, ui: &mut Ui, s: &State, meters: &Meters, art: &Art, spot: Spot, cards: bool) -> Look {
        let (want, seed) = wanted(s, art);
        let voice = s.sound.as_ref().map(|x| x.voice.clone());
        let place = [spot.center.x, spot.center.y, spot.radius];
        let current = self.bodies.last().map(|b| b.voice.clone());
        if current.is_none() {
            let there = SpringN::at([0.0], Motion::new(0.7, 1.0));
            self.bodies.push(Body { voice, seed, look: SpringN::at(want.pack(), MORPH), at: SpringN::at(place, FLY), there, leaving: None });
            self.awake = ui.time;
        } else if current != Some(voice.clone()) {
            (self.awake, self.kick) = (ui.time, 0.6);
            let card = voice.as_ref().and_then(|v| self.homes.get(v)).filter(|_| cards && !ui.reduced_motion);
            match card {
                Some(card) => {
                    let (c, r) = VoiceArt::framing(seed, card.w, card.h);
                    let still = Pose { level: 0.0, ..self.pose };
                    self.bodies.iter_mut().for_each(|b| b.leaving = b.leaving.or(Some(still)));
                    let mut there = SpringN::at([0.4], QUICK);
                    there.to = [1.0];
                    let at = SpringN::at([card.x + c.x, card.y + c.y, r], FLY);
                    self.bodies.push(Body { voice, seed, look: SpringN::at(want.pack(), MORPH), at, there, leaving: None });
                    // Someone who runs through the cards does not need a crowd.
                    let extra = self.bodies.len().saturating_sub(4);
                    self.bodies.drain(..extra);
                }
                // Chosen from somewhere else: the form is kneaded into the new one where it is.
                None => self.bodies.iter_mut().filter(|b| b.leaving.is_none()).for_each(|b| (b.voice, b.seed) = (voice.clone(), seed)),
            }
        }

        let on = s.live.on;
        let live = ui.ease(Id::new("live"), on, SMOOTH);
        // It also turns while a voice is on its way: something is happening.
        let loading = on && (s.live.loading.is_some() || s.live.silent == Some(Silent::Starting));
        let restless = loading || ui.time - self.awake < RESTLESS;
        let energy = ui.spring(Id::new("energy"), restless as u8 as f32, Motion::new(1.6, 1.0));
        self.bare = ui.ease(Id::new("bare"), on && s.live.as_me, SMOOTH);
        if self.frame != ui.frame_number() {
            self.frame = ui.frame_number();
            self.advance(ui, on, s.recording.is_some(), live, energy, meters);
            self.travel(ui, want, place, spot, cards);
        }
        if restless {
            ui.animate()
        }
        Look::unpack(&ui.springs(Id::new("look"), want.pack(), want.pack(), MORPH))
    }

    /// Takes over the form of the current voice from another screen, where it is, and brings it here.
    pub fn adopt(&mut self, ui: &mut Ui, voice: VoiceId, seed: u32, look: Look, center: Vec2, radius: f32) {
        ui.snap_spring(Id::new("look"), look.pack(), MORPH);
        let (look, at) = (SpringN::at(look.pack(), MORPH), SpringN::at([center.x, center.y, radius], FLY));
        self.bodies = vec![Body { voice: Some(voice), seed, look, at, there: SpringN::at([1.0], QUICK), leaving: None }];
        self.awake = ui.time;
    }

    fn advance(&mut self, ui: &mut Ui, on: bool, records: bool, live: f32, energy: f32, meters: &Meters) {
        let dt = ui.dt;
        let follow = |now: &mut f32, to: f32| {
            let speed = if to > *now { 32.0 } else { 9.0 };
            *now += (to - *now) * (1.0 - (-dt * speed).exp());
            if *now < 0.003 && to < 0.003 {
                *now = 0.0
            }
        };
        let heard = |there: bool, db: f32| if there { loudness(db) } else { 0.0 };
        follow(&mut self.pose.level, heard(on, meters.others().level_db));
        follow(&mut self.mic, heard(on || records, meters.mic().level_db));
        self.loud = self.pose.level;
        self.kick *= (-dt * 5.5).exp();
        if self.kick < 0.002 {
            self.kick = 0.0
        }
        self.pose.live = live;
        self.pose.presence = 1.0;
        self.pose.advance(dt, energy);
        if self.kick > 0.0 || self.pose.level > 0.0 || self.mic > 0.0 {
            ui.animate()
        } else if on || records {
            ui.wake_in(1.0 / LISTEN)
        }
    }

    fn travel(&mut self, ui: &mut Ui, want: Look, place: [f32; 3], spot: Spot, cards: bool) {
        let (dt, homes, mut moving) = (ui.dt, &self.homes, false);
        for b in &mut self.bodies {
            if b.leaving.is_some() {
                let home = b.voice.as_ref().and_then(|v| homes.get(v)).filter(|_| cards);
                (b.at.to, b.there.to) = match home {
                    Some(h) => {
                        let (c, r) = VoiceArt::framing(b.seed, h.w, h.h);
                        // It fades into its card, not on the way there.
                        let near = (b.at.x[0] - h.x - c.x).hypot(b.at.x[1] - h.y - c.y) < r * 0.7;
                        ([h.x + c.x, h.y + c.y, r], [if near { 0.0 } else { 1.0 }])
                    }
                    // Its card is out of sight: it sinks away.
                    None => ([place[0] - spot.radius * 0.35, place[1] + spot.radius * 0.8, spot.radius * 0.55], [0.0]),
                };
                (b.at.motion, b.there.motion) = (Motion::new(0.50, 1.0).px(), Motion::new(0.26, 1.0));
            } else {
                (b.at.to, b.look.to) = (place, want.pack());
                // Before a voice is picked there is only a hint of a form.
                b.there.to = [if b.voice.is_some() { 1.0 } else { 0.6 }];
                b.look.motion = MORPH;
            }
            moving |= b.at.step(dt) | b.there.step(dt) | b.look.step(dt);
        }
        self.bodies.retain(|b| b.leaving.is_none() || b.there.x[0] > 0.01);
        if moving {
            ui.animate()
        }
    }

    /// The forms, over the page.
    pub fn bodies(&mut self, ui: &mut Ui, cx: &mut Cx, spot: Spot, page: Place) {
        let orb = Id::new("orb");
        let hold = ui.response(orb);
        let toward = match ui.pointer {
            Some(p) if hold.hovered => (p - hold.rect.center()) * 0.055,
            _ => Vec2::ZERO,
        };
        let [px, py] = ui.springs(orb.with("pull"), [0.0; 2], [toward.x, toward.y], Motion::new(0.7, 0.55).px());
        let press = ui.spring(orb.with("press"), hold.pressed as u8 as f32, Motion::new(0.32, 0.45));
        let on = cx.state.live.on;
        if hold.clicked() {
            if page == Place::Voices {
                self.power(cx, !on)
            } else {
                cx.go(Place::Voices)
            }
        }
        let kick = self.kick * (1.0 - self.kick) * 1.2;
        for (i, b) in self.bodies.iter().enumerate() {
            let last = i + 1 == self.bodies.len();
            let [x, y, r] = b.at.x;
            let (lean, k) = if last { (vec2(px, py), 1.0 - 0.05 * press) } else { (Vec2::ZERO, 1.0) };
            let pose = b.leaving.unwrap_or(Pose { level: (self.pose.level + kick).min(1.2), ..self.pose });
            let (look, shaders) = (Look::unpack(&b.look.x), cx.art.shaders);
            // A picture is kept while only its size and place change: draw it at a few fixed sizes.
            let full = spot.radius * 1.5f32.powf(((r / spot.radius).ln() / 1.5f32.ln() - 0.02).ceil());
            let (center, scale, there) = (vec2(x, y) + lean, r / full * k, b.there.x[0].clamp(0.0, 1.0));
            ui.add(El::row().key(("body", i)).cover().paint(move |p, _| {
                p.with_opacity(there, |p| {
                    let m = Affine::translate(center) * Affine::scale(scale, scale);
                    p.with_transform(m, |p| shaders.paint_body(p, &look, &pose, Vec2::ZERO, full))
                })
            }));
        }
        let (c, r) = (spot.center, spot.radius * 0.9);
        let label = match (page == Place::Voices, on) {
            (false, _) => "Back to the stage",
            (_, true) => "Voice on. Click to stop",
            (_, false) => "Voice off. Click to start",
        };
        let touch = El::row().at(c.x - r, c.y - r).size(r * 2.0, r * 2.0).radius(r).sense(Sense::CLICK);
        ui.add_as(orb, touch.cursor(Cursor::Pointer).access(Role::Image, label));
    }

    /// The forms that can be seen, the current one last: voice, centre and radius.
    pub fn forms(&self) -> Vec<(Option<VoiceId>, Vec2, f32)> {
        self.bodies.iter().map(|b| (b.voice.clone(), vec2(b.at.x[0], b.at.x[1]), b.at.x[2])).collect()
    }

    /// How the form moves right now.
    pub fn pose(&self) -> Pose {
        self.pose
    }

    pub fn power(&mut self, cx: &Cx, on: bool) {
        cx.send(Command::Power(on));
        self.kick = 0.8;
    }

    /// The light of the room, behind everything. When the form is in the dock its light comes from
    /// below, like a sun that has set.
    pub fn room(&self, ui: &mut Ui, art: &Art, look: &Look, spot: Spot, away: bool) {
        let to = if away { [ui.size.x * 0.5, ui.size.y + spot.radius * 0.55, spot.radius] } else { [spot.center.x, spot.center.y, spot.radius] };
        let [x, y, radius] = ui.springs(Id::new("lamp"), to, to, Motion::new(0.62, 1.0).px());
        let spot = Spot { center: vec2(x, y), radius };
        let (shaders, look, mut pose) = (art.shaders, *look, self.pose);
        // The rings of a loud word belong around the form, not around a sunset.
        let near = 1.0 - ui.ease(Id::new("lamp-away"), away, FLUID).clamp(0.0, 1.0);
        pose.level = (pose.level + self.kick * (1.0 - self.kick)).min(1.2) * near;
        ui.add(El::row().key("room").cover().paint(move |p, r| shaders.paint_room(p, r, &look, &pose, spot.center, spot.radius)));
    }

    /// The window lost the keyboard, and perhaps it is covered and will not be drawn again: whatever
    /// was only held ends now. The real voice must never stay on by accident.
    pub fn let_go(&mut self, core: &Core) {
        if self.speak.release() {
            core.send(Command::SpeakAsMe(false))
        }
        if self.compare.release() {
            core.send(Command::Compare(false))
        }
    }

    /// How wide the stage is in a window of this width.
    pub fn width(w: f32) -> f32 {
        (w * 0.385).clamp(320.0, 560.0)
    }

    /// Where the form rests on the stage: in the middle of what the words leave free.
    pub fn spot(&self, ui: &mut Ui) -> Spot {
        let (w, top) = (Self::width(ui.size.x), crate::shell::top_line(ui));
        let words = ui.rect(Self::words_id());
        let floor = if words.h > 0.0 { words.y } else { ui.size.y - 236.0 };
        let room = (floor - top - 18.0).max(120.0);
        // Swollen by a loud word it is a good tenth larger than its radius.
        let radius = (room * 0.44).min(w * 0.35);
        let y = top + 2.0 + radius * 1.12 + (room - radius * 2.24).max(0.0) * 0.38;
        // The words may grow and shrink; the form follows softly.
        let [y, radius] = ui.springs(Id::new("spot"), [y, radius], [y, radius], FLUID.px());
        Spot { center: vec2(w * 0.5, y), radius }
    }

    fn words_id() -> Id {
        Id::new("stage-words")
    }

    /// Name, status and controls. `k` is 1 while the stage is open, and `here` is false as soon as it is left.
    /// `sound` is the panel beside it.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, k: f32, here: bool, sound: &mut bool) {
        let (s, t) = (cx.state, ui.theme);
        let l = &s.live;
        let stage = Self::width(ui.size.x);
        let w = stage - 58.0;
        let narrow = stage < 400.0;
        let col = El::col().key("words").pin([None, None, Some(26.0), Some(30.0)]).w(w).gap(13.0);
        let col = col.opacity(k).shift(-40.0 * (1.0 - k), 0.0);
        ui.with_as(Self::words_id(), col, |ui| {
            self.name(ui, s, w, here);
            // One paragraph that always says the most useful thing.
            let found = words::trouble(s).filter(|_| here);
            if self.trouble.map(|x| x.0) != found.map(|n| n.id) {
                self.trouble = found.map(|n| (n.id, ui.time))
            }
            // What is over in a moment, such as a device that starts again, is not worth a box.
            let since = self.trouble.map_or(0.0, |x| ui.time - x.1);
            if found.is_some() && since < PATIENCE {
                ui.wake_in(PATIENCE - since + 0.001)
            }
            let found = found.filter(|_| since >= PATIENCE || k < 0.999);
            // Everything above it glides when it becomes larger.
            let slot = Id::new("stage-slot");
            // Its height as measured in the last picture. The layout rounds to whole pixels, one up or one down
            // depending on where it lies, so a pixel is not a change.
            let tall = ui.state(slot.with("tall"), || 0.0, |ui, t: &mut f32| {
                let now = ui.rect(slot).h;
                if (now - *t).abs() > 1.5 {
                    *t = now
                }
                *t
            });
            let h = ui.spring(slot.with("h"), tall, FLUID.px());
            let el = El::col().key("slot").w(w);
            let el = if (h - tall).abs() > 0.5 { el.clip() } else { el };
            ui.with(if tall > 0.0 { el.h(h) } else { el }, |ui| {
                ui.with_as(slot, El::col().w(w), |ui| match found {
                Some(n) => {
                    let come = ui.spring_from(slot.with(n.id as usize), 0.0, 1.0, Motion::new(0.5, 1.0));
                    let el = El::col().key(("box", n.id as usize)).w(w).opacity(((come - 0.25) / 0.75).max(0.0)).shift(0.0, 14.0 * (1.0 - come));
                    ui.with(el, |ui| trouble(ui, cx, n, narrow));
                }
                None => {
                    let about = s.sound.as_ref().and_then(|x| cx.art.voice(&x.voice)).map(|v| v.info.about.clone());
                    let line = match about {
                        None if s.revision == 0 => "One moment.".into(),
                        None if !l.on => "Every card is a voice. Click one and it comes here.".into(),
                        Some(_) if !l.on && l.hear == Hear::Checking => "You will hear yourself when you start.".into(),
                        Some(a) if !l.on => a,
                        _ => words::status(s),
                    };
                    swap_text(ui, "status", line, type_::BODY, if l.as_me || l.on && l.muted { t.text } else { t.soft }, w);
                }
                });
            });
            self.live_row(ui, cx, narrow);
            self.actions(ui, cx, narrow, sound);
        });
    }

    /// Who is heard.
    pub fn title(s: &State) -> String {
        match &s.sound {
            _ if s.live.on && s.live.as_me => "Your real voice".into(),
            Some(x) => words::name_of(s, &x.voice),
            None => "Pick a voice".into(),
        }
    }

    /// The name in large letters. A new one pushes the old one out.
    fn name(&mut self, ui: &mut Ui, s: &State, w: f32, here: bool) {
        let title = Self::title(s);
        // Seen again after a while: the name from then does not leave now.
        let frame = ui.frame_number();
        if frame - std::mem::replace(&mut self.named, frame) > 2 && self.title.as_ref().is_some_and(|t| t.1 != title) {
            let n = self.title.as_ref().map_or(0, |t| t.0 + 2);
            ui.snap_spring(Id::new("title").with(n), [1.0], Motion::new(0.50, 0.92));
            self.title = Some((n, title.clone(), None))
        }
        let (serial, _, before) = match self.title.take() {
            Some((n, old, before)) if old == title => (n, old, before),
            Some((n, old, _)) => (n + 1, title.clone(), Some(old)),
            None => (0, title.clone(), None),
        };
        let hero = if ui.size.y < 640.0 { 50.0 } else { type_::HERO.size };
        let hero = TextStyle { size: hero, ..type_::HERO };
        // A long name is set smaller, and a very long one takes two lines.
        let set = |ui: &mut Ui, words: &str| {
            let sized = |k: f32| TextStyle { size: hero.size * k, tracking: hero.tracking * k, ..hero };
            let mut k = w / ui.measure(words, &hero).x.max(1.0);
            if k >= 0.6 {
                return (sized(k.min(1.0)), hero.size * k.min(1.0));
            }
            k = 0.6;
            let mut high = ui.text_mut().layout(words, &sized(k).wrap(), Some(w)).size.y;
            while high > 2.5 * hero.size * k && k > 0.3 {
                k *= 0.93;
                high = ui.text_mut().layout(words, &sized(k).wrap(), Some(w)).size.y
            }
            (sized(k).wrap(), high)
        };
        let high = set(ui, &title).1;
        let high = ui.spring(Id::new("title-high"), high, FLUID.px());
        ui.with(El::row().key("name").w(w).h(high), |ui| {
            let line = |ui: &mut Ui, n: usize, words: &str, shown: bool| {
                let id = Id::new("title").with(n);
                // The very first one is simply there.
                let from = if shown && n > 0 { 0.0 } else { 1.0 };
                let k = ui.springs(id, [from], [shown as u8 as f32], Motion::new(0.50, 0.92))[0];
                let (o, d) = (k.clamp(0.0, 1.0), 1.0 - k);
                // The old one is mostly gone before the new one can be read.
                let o = if shown { ((o - 0.25) / 0.75).max(0.0) } else { ((o - 0.55) / 0.45).max(0.0) };
                if o < 0.01 && !shown {
                    return false;
                }
                let (style, high) = set(ui, words);
                let el = El::row().key(("line", n)).at(0.0, 0.0).max_w(w).h(high).layer(o, 7.0 * d.abs());
                let el = el.shift(0.0, if shown { 34.0 * d } else { -26.0 * d });
                // In the dock the same name goes on in small letters.
                let el = if shown && here { el.shared("voice-name", FLUID) } else { el.opacity(if here { 1.0 } else { 0.0 }) };
                ui.with(el, |ui| {
                    let text = El::text(words.to_string(), style);
                    ui.add(if shown { text.access(Role::Heading, words) } else { text })
                });
                true
            };
            let mut keep = None;
            if let Some(b) = &before
                && line(ui, serial - 1, b, false)
            {
                keep = before.clone();
            }
            line(ui, serial, &title, true);
            self.title = Some((serial, title, keep));
        });
    }

    /// What is only there while the voice is on.
    fn live_row(&mut self, ui: &mut Ui, cx: &mut Cx, narrow: bool) {
        let l = &cx.state.live;
        // Without a way to other apps there is nobody to speak to.
        let reaches = matches!(cx.state.setup, MicSetup::Ready { .. } | MicSetup::Outdated { .. });
        let Some(k) = ui.presence(Id::new("live-row"), l.on && (reaches || l.as_me), FLUID) else { return };
        let now = ui.time;
        let el = El::row().key("live-row").h(34.0 * k.clamp(0.0, 1.0)).opacity((k - 0.5) * 2.0).gap(8.0).shift(0.0, 12.0 * (1.0 - k));
        ui.with(el, |ui| {
            // Not a microphone: that is the sign for muting, right below.
            let (label, icon) = if l.as_me { ("Back to the voice", icon::RESET) } else { ("Speak as me", icon::PERSON) };
            let r = Button::new(label).key("as-me").icon(icon).height(34.0).selected(l.as_me).show(ui);
            if let Some(on) = self.speak.follow(&r, l.as_me, true, now) {
                cx.send(Command::SpeakAsMe(on))
            }
            // While it is on the words above say so; nothing may lie over them.
            ui.tooltip(&unless(r, l.as_me), "Others hear your real voice. Hold it, or click to keep it on.");
            let hears = matches!(l.hear, Hear::On | Hear::Late);
            if hears && !l.as_me || l.comparing {
                let label = if narrow { "Compare" } else { "Hold to compare" };
                let r = Button::new(label).key("compare").selected(l.comparing).icon(icon::HEADPHONES).height(34.0).show(ui);
                ui.tooltip(&r, "Hold it to hear your own voice. Others notice nothing.");
                if let Some(on) = self.compare.follow(&r, l.comparing, false, now) {
                    cx.send(Command::Compare(on))
                }
            }
        });
    }

    fn actions(&mut self, ui: &mut Ui, cx: &mut Cx, narrow: bool, sound: &mut bool) {
        let s = cx.state;
        let l = &s.live;
        let mute = l.on || l.muted;
        // What has to be found in a hurry says its name; the others say it as long as there is room.
        let room = Self::width(ui.size.x) - 58.0;
        let named: f32 = ["Stop", if mute { "Unmute" } else { "" }, "Hear myself", "Sound"].iter().filter(|l| !l.is_empty()).map(|l| ui.measure(l, &type_::BUTTON).x + 55.5 + 9.0).sum();
        let sound_named = !narrow && named - 9.0 <= room;
        ui.with(El::row().key("actions").gap(9.0), |ui| {
            let (label, icon) = if l.on { ("Stop", icon::STOP) } else { ("Start", icon::PLAY) };
            let none = s.sound.is_none() && !l.on;
            // In a narrow window the square alone stops, so that muting can say its name.
            let r = if narrow && mute {
                IconButton::new(icon, label).key("power").size(42.0).selected(true).show(ui)
            } else {
                Button::new(label).icon(icon).primary().key("power").height(42.0).disabled(none).show(ui)
            };
            if r.clicked() {
                self.power(cx, !l.on)
            }
            if mute {
                let (icon, label) = if l.muted { (icon::MIC_OFF, "Unmute") } else { (icon::MIC, "Mute") };
                let r = Button::new(label).key("mute").icon(icon).height(42.0).selected(l.muted).show(ui);
                ui.tooltip(&r, "Or press M");
                if r.clicked() {
                    cx.send(Command::Mute(!l.muted))
                }
            }
            self.hear(ui, cx, narrow);
            // A dot says that the voice is not as it was made.
            let tuned = s.sound.as_ref().is_some_and(|x| x.tuning != Default::default());
            let dot = ui.ease(Id::new("tuned"), tuned && !*sound, SNAPPY).clamp(0.0, 1.0);
            let accent = ui.theme.accent;
            ui.with(El::row().key("sound"), |ui| {
                let r = if !sound_named {
                    IconButton::new(icon::SLIDERS, "Sound").size(42.0).selected(*sound).show(ui)
                } else {
                    Button::new("Sound").icon(icon::SLIDERS).selected(*sound).height(42.0).show(ui)
                };
                if r.clicked() {
                    *sound = !*sound
                }
                ui.add(El::row().key("dot").pin([Some(2.0), Some(3.0), None, None]).size(9.0, 9.0).radius(4.5).bg(accent).scale(dot).opacity(dot));
            });
        });
    }

    fn hear(&mut self, ui: &mut Ui, cx: &mut Cx, narrow: bool) {
        let hear = &cx.state.live.hear;
        let on = matches!(hear, Hear::On | Hear::Late | Hear::Checking);
        let blocked = matches!(hear, Hear::Blocked(_));
        let icon = if blocked { icon::WARNING } else { icon::HEADPHONES };
        let r = if narrow {
            IconButton::new(icon, "Hear myself").size(42.0).selected(on).show(ui)
        } else {
            Button::new("Hear myself").icon(icon).selected(on).height(42.0).show(ui)
        };
        match hear {
            // The box above the buttons says it already.
            Hear::Blocked(_) if words::trouble(cx.state).is_some() => ui.tooltip(&unless(r, true), ""),
            Hear::Blocked(b) => ui.tooltip(&r, words::blocked(b)),
            Hear::Late => ui.tooltip(&r, "A little late. Turn it off if it disturbs you."),
            Hear::Checking if cx.state.live.on => ui.tooltip(&r, "Measuring the delay first."),
            Hear::Checking => ui.tooltip(&r, "You will hear yourself when you start."),
            Hear::On => ui.tooltip(&r, "You hear what others hear."),
            Hear::Off => ui.tooltip(&r, "Play the changed voice in your headphones."),
        }
        if r.clicked() {
            cx.send(hear_myself(cx.state))
        }
    }

    /// Nobody can miss this: the window loses its colour and gets a white frame that swells with
    /// the real voice.
    pub fn frame(&self, ui: &mut Ui) {
        let (k, level, top) = (self.bare, self.loud, crate::shell::top_line(ui));
        if k < 0.004 {
            return;
        }
        ui.overlay("real-voice", false, |ui| {
            ui.add(El::row().cover().paint(move |p, r| {
                // It stays in the margin and below the line at the top: what stands there must be readable.
                let deep = (16.0 + 14.0 * level) * k;
                let (c, none) = (WHITE.alpha((0.35 + 0.65 * level.min(1.0)) * k), WHITE.alpha(0.0));
                let (y, h) = (r.y + top, r.h - top);
                let sides = [
                    (rect(r.x, r.bottom() - deep, r.w, deep), Fill::vertical(none, c)),
                    (rect(r.x, y, deep, h), Fill::Linear(vec2(0.0, 0.0), vec2(1.0, 0.0), c, none)),
                    (rect(r.right() - deep, y, deep, h), Fill::Linear(vec2(0.0, 0.0), vec2(1.0, 0.0), none, c)),
                ];
                sides.into_iter().for_each(|(at, fill)| p.quad(Quad::new(at, fill).smooth(0.0)));
                p.quad(Quad::new(r.inset(-3.0), CLEAR).radius(15.0).border(3.0 + 6.0 * k, WHITE.alpha(k.min(1.0))));
            }));
        });
    }
}

/// The same response, or one that calls for no tooltip.
fn unless(r: Response, silent: bool) -> Response {
    let mut r = r;
    (r.hovered, r.focus_visible) = (r.hovered && !silent, r.focus_visible && !silent);
    r
}

/// The command behind "Hear myself": on if nothing is heard, off if something is, or is meant to be.
pub fn hear_myself(s: &State) -> Command {
    use vc_core::state::Blocked;
    let on = matches!(s.live.hear, Hear::Off | Hear::Blocked(Blocked::Howl | Blocked::TooLate(_)));
    Command::HearMyself { on, anyway: false }
}
