//! The voices as cards with their living forms, to hear and pick: first the few best ones with those of one's own, and
//! behind one button the whole library, to search and filter.

use super::{Cx, Dialog, stage::Stage};
use crate::{widgets, words};
use std::{collections::HashSet, sync::Arc};
use vc_core::{
    AppAction, Command, State,
    library::{self, Height, Query, Sort, Tone},
    state::{List, Progress as Work, Side},
};
use vc_ui::{
    input::{Cursor, Key, NamedKey},
    prelude::*,
    voice::{Look, Pose, VoiceArt},
};
use vc_voice::{Kind as Sort_, Presents, Voice, VoiceId};

/// Width of the strip with the scroll bar.
const RAIL: f32 = 40.0;
/// Resting on a card this long plays it, seconds.
const DWELL: f64 = 0.5;
const RADIUS: f32 = 19.0;
const GAP: f32 = 12.0;
const LIGHT: f32 = 24.0;

/// What the sample of a voice is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heard {
    /// Being converted, 0..1.
    Preparing(f32),
    Playing,
}

/// Whether the user's own sentence is being played, or prepared, in this voice.
pub fn heard(s: &State, id: &VoiceId) -> Option<Heard> {
    let sample = s.library.sample.as_ref()?;
    let take = s.takes.iter().find(|t| t.id == *sample)?;
    if s.player.playing
        && s.player.take.as_ref() == Some(sample)
        && let Side::Version(i) = s.player.side
        && take.versions.get(i).is_some_and(|v| v.sound.voice == *id)
    {
        return Some(Heard::Playing);
    }
    take.versions.iter().filter(|v| v.sound.voice == *id).find_map(|v| match v.progress {
        Work::Waiting => Some(Heard::Preparing(0.0)),
        Work::Working(x) => Some(Heard::Preparing(x)),
        _ => None,
    })
}

#[derive(Default)]
pub struct Voices {
    query: Query,
    /// Put the cursor into the search field.
    find: bool,
    /// The card the arrows are on. It follows the chosen voice.
    cursor: Option<VoiceId>,
    chosen: Option<VoiceId>,
    /// The card somebody rests on, and since when.
    rest: Option<(VoiceId, f64)>,
    /// The voice that plays because somebody rested on it.
    asked: Option<VoiceId>,
    /// Where the pointer was in the last picture, and where it stood when a card moved below it: nobody
    /// rests on that card until the pointer moves.
    pointer: Option<Vec2>,
    /// The voice below the files that somebody holds over the window.
    landing: Option<VoiceId>,
    unasked: Option<Vec2>,
    about: Option<About>,
    accents: (List<Arc<Voice>>, Vec<String>, Vec<Sort_>),
    order: Order,
    /// The query has just been changed.
    changed: bool,
    /// Something has been drawn, so what changes from now on is seen to change.
    drawn: bool,
    /// Come back from the whole library with the keyboard: it goes on at the button that led there.
    returned: bool,
}

/// What happens on the cards of one page.
struct Page<'a> {
    stage: &'a mut Stage,
    hover: &'a mut Option<VoiceId>,
    act: Option<Act>,
    /// Cards above this line are behind the bar.
    top: f32,
    /// This page is not on its way out.
    here: bool,
}

/// The cards in the order in which they lie there. "Best match" follows the user's pitch, which the
/// core keeps learning while they speak, but cards must not start to wander by themselves: a new
/// order of the same voices waits until the user asks for one or comes back.
#[derive(Default)]
struct Order {
    /// What the core said last.
    core: List<VoiceId>,
    shown: Vec<VoiceId>,
    /// When the user asked for another order: the next change within a second is the answer.
    asked: f64,
    seen: u64,
}

impl Order {
    fn follow(&mut self, core: &List<VoiceId>, frame: u64, now: f64) {
        let back = frame - self.seen > 2;
        self.seen = frame;
        if self.core == *core && !back {
            return;
        }
        let same = || core.len() == self.shown.len() && core.iter().collect::<HashSet<_>>() == self.shown.iter().collect();
        if back || now - self.asked < 1.0 || !same() {
            (self.shown, self.asked) = (core.to_vec(), -1.0);
        }
        self.core = core.clone();
    }
}

/// A card that has grown into a page about its voice.
struct About {
    id: VoiceId,
    closing: bool,
    /// Shows where the voice comes from instead of how it sounds.
    origin: bool,
    /// Its name on the card is this far above the card's lower edge.
    foot: f32,
}

const TONES: [Tone; 4] = [Tone::Breathy, Tone::Gritty, Tone::Bright, Tone::Warm];
const GENDERS: [Presents; 3] = [Presents::Feminine, Presents::Masculine, Presents::Between];
const HEIGHTS: [Height; 3] = [Height::Deep, Height::Middle, Height::High];
const SORTS: [Sort; 4] = [Sort::BestMatch, Sort::Pitch, Sort::Name, Sort::Recent];

impl Voices {
    /// Whether the whole library is open.
    fn whole(s: &State) -> bool {
        s.library.all || s.library.best.is_empty()
    }
    /// Where the cards begin, below the line with the places.
    pub fn ceiling(s: &State) -> f32 {
        if Self::whole(s) { 90.0 } else { 0.0 }
    }
    /// Shows every voice again, best match first. Who has none yet begins with the best ones.
    pub fn show_all(&mut self, cx: &Cx) {
        if cx.state.sound.is_some() {
            cx.send(Command::AllVoices(true))
        }
        self.query = Query::default();
        self.about = None;
        self.changed = true;
        cx.send(Command::Search(self.query.clone()));
    }
    pub fn find(&mut self) {
        self.find = true
    }
    /// Puts the topmost thing away. Returns false if there was none.
    pub fn back(&mut self, cx: &Cx) -> bool {
        if let Some(a) = self.about.as_mut().filter(|a| !a.closing) {
            a.closing = true;
            return true;
        }
        if self.query != Query::default() && Self::whole(cx.state) {
            self.show_all(cx);
            return true;
        }
        false
    }
    pub fn about_is_open(&self) -> bool {
        self.about.is_some()
    }

    /// `push` is the width that the sound panel takes away on the right.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, stage: &mut Stage, push: f32, landing: Option<&VoiceId>) {
        self.landing = landing.cloned();
        let s = cx.state;
        let (left, top) = (Stage::width(ui.size.x), cx.area.y);
        let right = ui.size.x - RAIL - push;
        let l = &s.library;
        if self.accents.0 != l.voices {
            let mut accents: Vec<String> = l.voices.iter().map(|v| v.info.accent.clone()).filter(|a| known(a)).collect();
            accents.sort();
            accents.dedup();
            let kinds = [Sort_::Human, Sort_::Character, Sort_::Cloned, Sort_::Blended];
            let kinds = kinds.into_iter().filter(|k| l.voices.iter().any(|v| v.info.kind == *k)).collect();
            self.accents = (l.voices.clone(), accents, kinds);
        }
        let chosen = s.sound.as_ref().map(|x| x.voice.clone());
        if chosen != self.chosen {
            (self.cursor, self.chosen) = (chosen.clone(), chosen.clone());
        }

        // The search has all of them.
        let all = Self::whole(s);
        if self.find && !all {
            cx.send(Command::AllVoices(true))
        }
        let mut hover = None;
        stage.homes.clear();
        for whole in [false, true] {
            let (id, here) = (Id::new("voices-page").with(whole as usize), whole == all);
            if here && !std::mem::replace(&mut self.drawn, true) {
                ui.snap_spring(id, [1.0], SMOOTH)
            }
            // The one that is left is gone before the other one arrives.
            let Some(k) = ui.presence(id, here, Motion::new(0.42, 1.0)) else { continue };
            let k = ((k - 0.45) / 0.55).clamp(0.0, 1.0);
            if k <= 0.001 && !here {
                continue;
            }
            let el = El::row().key(("page", whole as usize)).cover().opacity(k).shift(if whole { 30.0 } else { -30.0 } * (1.0 - k), 0.0);
            ui.with(el, |ui| {
                let page = Page { stage: &mut *stage, hover: &mut hover, act: None, top: top + Self::ceiling(s), here };
                if !whole {
                    return self.few(ui, cx, page, rect(left, top, right - left, ui.size.y - top));
                }
                if std::mem::take(&mut self.changed) {
                    self.order.asked = ui.time
                }
                self.order.follow(&l.shown, ui.frame_number(), ui.time);
                let grid = self.grid(ui, cx, page, rect(left - 6.0, top + 90.0, ui.size.x - left + 6.0, ui.size.y - top - 90.0), right);
                if self.order.shown.is_empty() {
                    self.nothing(ui, cx, rect(left, top + 60.0, right - left, ui.size.y - top - 60.0));
                }
                // The panel comes in beside it, so it does not jump out of the way.
                let w = ui.spring(Id::new("bar-width"), right - left, FLUID.px());
                self.bar(ui, cx, rect(left, top + 6.0, w, 78.0));
                self.rail(ui, cx, &grid, rect(right + 9.0, top + 104.0, 22.0, ui.size.y - top - 104.0 - 34.0));
            });
        }
        self.keys(ui, cx, hover.clone());
        self.listen(ui, cx, hover);
        self.page(ui, cx, stage, rect(left, top, right - left, ui.size.y - top));
    }

    fn change(&mut self, cx: &Cx, f: impl FnOnce(&mut Query)) {
        f(&mut self.query);
        self.changed = true;
        cx.send(Command::Search(self.query.clone()));
    }

    // ---- the bar ----------------------------------------------------------------------------------

    fn bar(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect) {
        let mut q = self.query.clone();
        let wide = at.w > 540.0;
        let dim = ui.ease(Id::new("about-dim"), self.about.as_ref().is_some_and(|a| !a.closing), FLUID);
        ui.with(El::col().key("bar").at(at.x, at.y).w(at.w).gap(10.0).opacity(1.0 - 0.72 * dim), |ui| {
            ui.with(El::row().w_full().gap(10.0), |ui| {
                if !cx.state.library.best.is_empty() && Button::new("Best voices").show(ui).clicked() {
                    cx.send(Command::AllVoices(false));
                    // Where the arrows were cannot be seen from there.
                    self.cursor = self.chosen.clone();
                    self.returned = ui.on_keyboard()
                }
                ui.with(El::row().grow(1.0).key("field"), |ui| {
                    if std::mem::take(&mut self.find) {
                        let field = TextField::id(ui, "Search voices");
                        ui.set_focus(Some(field));
                    }
                    TextField::search("Search voices").hint("/").show(ui, &mut q.text);
                });
                if wide {
                    ui.with(El::row().w(272.0), |ui| {
                        let mut i = q.height.and_then(|h| HEIGHTS.iter().position(|x| *x == h)).map_or(0, |i| i + 1);
                        if Segmented::new("Pitch", &["All", "Deep", "Middle", "High"]).show(ui, &mut i) {
                            q.height = i.checked_sub(1).map(|i| HEIGHTS[i])
                        }
                    });
                }
            });
            ui.with(El::row().w_full().h(30.0).gap(7.0), |ui| {
                // Filters that do not fit are left out; the search finds the same words. One that
                // is in use always stays.
                let mut room = at.w - 34.0;
                let mut fits = |ui: &mut Ui, name: &str, used: Option<&str>| {
                    let w = ui.measure(used.unwrap_or(name), &type_::BUTTON).x + 45.0;
                    room -= w;
                    let ok = room >= 0.0 || used.is_some();
                    if !ok {
                        room += w
                    }
                    ok
                };
                let heart = if q.favourites { icon::HEART_FILLED } else { icon::HEART };
                let r = widgets::chip(ui, "Favourites only", "", Some(heart), q.favourites);
                ui.tooltip(&r, "Favourites only");
                if r.clicked() {
                    q.favourites = !q.favourites
                }
                fn pick<T: Copy + PartialEq>(ui: &mut Ui, name: &'static str, all: &[T], word: fn(T) -> &'static str, v: &mut Option<T>) {
                    let options: Vec<String> = all.iter().map(|x| word(*x).into()).collect();
                    let mut i = v.and_then(|v| all.iter().position(|x| *x == v));
                    if widgets::choose(ui, name, Some("Any"), &options, &mut i) {
                        *v = i.map(|i| all[i])
                    }
                }
                if !wide && fits(ui, "Pitch", q.height.map(words::height)) {
                    pick(ui, "Pitch", &HEIGHTS, words::height, &mut q.height);
                }
                if fits(ui, "Tone", q.tone.map(words::tone)) {
                    pick(ui, "Tone", &TONES, words::tone, &mut q.tone);
                }
                if fits(ui, "Gender", q.presents.map(words::presents)) {
                    pick(ui, "Gender", &GENDERS, words::presents, &mut q.presents);
                }
                let (_, accents, kinds) = &self.accents;
                if accents.len() > 1 && fits(ui, "Accent", q.accent.as_deref()) {
                    let mut i = q.accent.as_ref().and_then(|a| accents.iter().position(|x| x == a));
                    if widgets::choose(ui, "Accent", Some("Any"), accents, &mut i) {
                        q.accent = i.map(|i| accents[i].clone())
                    }
                }
                if kinds.len() > 1 && fits(ui, "Kind", q.kind.map(words::kind)) {
                    pick(ui, "Kind", kinds, words::kind, &mut q.kind);
                }
                let plain = Query { sort: q.sort, text: q.text.clone(), ..Default::default() };
                if q != plain && fits(ui, "Clear", None) && Button::new("Clear").kind(Kind::Plain).height(30.0).show(ui).clicked() {
                    q = plain
                }
                ui.add(El::spacer());
                let options: Vec<String> = SORTS.iter().map(|x| words::sort(*x).into()).collect();
                let mut i = SORTS.iter().position(|x| *x == q.sort);
                let order = q.sort;
                if fits(ui, words::sort(order), None) && widgets::choose(ui, "Order", None, &options, &mut i) {
                    q.sort = SORTS[i.unwrap_or(0)]
                }
            });
        });
        if q != self.query {
            self.change(cx, |old| *old = q)
        }
    }

    // ---- the cards --------------------------------------------------------------------------------

    /// The best voices in large cards, below them the way to all others, then the user's own.
    fn few(&mut self, ui: &mut Ui, cx: &mut Cx, mut page: Page, at: Rect) {
        let l = &cx.state.library;
        let (best, yours, count) = (l.best.clone(), library::yours(l, self.chosen.as_ref()), l.voices.len());
        let voices: Vec<VoiceId> = best.iter().map(|b| b.voice.clone()).collect();
        // One row where there is room for it, otherwise two.
        let (n, wide) = (best.len(), |cols: usize| (at.w + GAP) / cols as f32 - GAP);
        let cols = if wide(n) >= 150.0 { n } else { Some(n.div_ceil(2)).filter(|c| wide(*c) >= 120.0).unwrap_or(2) };
        // The narrowest a card gets, its height for its width, and the least of that.
        let shapes = [("Best voices", &voices, wide(cols) - 0.5, 0.72, 128.0), ("Yours", &yours, 134.0, 1.16, 0.0)];
        let dim = ui.ease(Id::new("about-dim"), self.about.as_ref().is_some_and(|a| !a.closing), FLUID);
        // Around the cards there is room for the light of the chosen one.
        let el = El::row().key("few").at(at.x - LIGHT, at.y).size(at.w + 2.0 * LIGHT, at.h).fade_edges([12.0, 0.0, 30.0, 0.0]);
        ui.scroll_y(el.opacity((1.0 - 0.72 * dim) * (1.0 - 0.42 * page.stage.bare)), |ui| {
            let mut y = 12.0;
            for (name, ids, min, ratio, least) in shapes {
                if ids.is_empty() {
                    continue;
                }
                ui.add(El::text(name, type_::TITLE).key((name, 0)).at(LIGHT, y).access(Role::Heading, name));
                y += 36.0 - LIGHT;
                let tall = move |w: f32| (w * ratio).max(least);
                let cols = ((at.w + GAP) / (min + GAP)).floor().max(1.0);
                let h = (ids.len() as f32 / cols).ceil() * (tall((at.w + GAP) / cols - GAP) + GAP) - GAP + 2.0 * LIGHT;
                let index: Vec<usize> = ids.iter().map(|v| cx.art.index(v).unwrap_or(usize::MAX)).collect();
                let label = |i: usize| best.get(i).filter(|_| name == "Best voices").map(|b| b.label.as_str());
                let names = |i: usize| {
                    let v = cx.state.library.voices.get(index[i]).map_or_else(String::new, |v| format!("{}, {}", v.info.name, v.info.tagline));
                    label(i).map_or(v.clone(), |l| format!("{l}: {v}"))
                };
                let current = self.cursor.as_ref().and_then(|v| ids.iter().position(|x| x == v));
                let grid = Grid::new(name, ids.len()).columns(min, tall).gap(GAP).pads([LIGHT; 4]).width(at.w + 2.0 * LIGHT).current(current).keys(|i| index[i]).names(names);
                let event = grid.show(ui, El::row().at(0.0, y).size(at.w + 2.0 * LIGHT, h), |ui, cell| self.card(ui, cx, &mut page, cell, &ids[cell.index], label(cell.index)));
                if event.moved.is_some()
                    && let Some(f) = ui.focused()
                {
                    ui.reveal(f)
                }
                self.acted(cx, &mut page, ids, &event);
                y += h - LIGHT + GAP;
                if name == "Best voices" {
                    ui.with(El::row().key("more").at(LIGHT, y), |ui| {
                        if std::mem::take(&mut self.returned) {
                            let id = Button::id(ui, "all");
                            ui.set_focus(Some(id))
                        }
                        if Button::new(format!("All {count} voices")).key("all").show(ui).clicked() {
                            cx.send(Command::AllVoices(true));
                            self.find = ui.on_keyboard()
                        }
                    });
                    y += 38.0 + 26.0
                }
            }
            ui.add(El::row().key("end").at(0.0, 0.0).size(1.0, y));
        });
    }

    /// Fills a cell of a grid, and keeps what the pointer does there.
    fn card(&self, ui: &mut Ui, cx: &mut Cx, page: &mut Page, cell: &Cell, id: &VoiceId, label: Option<&str>) {
        let Some(voice) = cx.art.voice(id).cloned() else { return };
        let r = cell.response;
        if page.here && r.rect.center().y > page.top && r.rect.w > 0.0 {
            page.stage.homes.insert(id.clone(), r.rect);
        }
        if r.hovered || (r.focus_visible && page.hover.is_none()) {
            *page.hover = Some(id.clone())
        }
        let hidden = self.about.as_ref().is_some_and(|a| a.id == *id);
        let card = Card { id, voice: &voice, label, picked: self.chosen.as_ref() == Some(id), hidden, landing: self.landing.as_ref() == Some(id), pose: page.stage.pose(), scale: ui.scale };
        if let Some(a) = card.ui(ui, cx, cell).or(r.right_clicked().then(|| Act::About(id.clone()))) {
            page.act = Some(a)
        }
    }

    /// Does what was asked for on the cards of a grid.
    fn acted(&mut self, cx: &mut Cx, page: &mut Page, shown: &[VoiceId], event: &GridEvent) {
        if let Some(i) = event.moved {
            self.cursor = shown.get(i).cloned()
        }
        match page.act.take() {
            Some(Act::Favourite(id, on)) => cx.send(Command::Favourite(id, on)),
            Some(Act::Play(id)) => play(cx, &id),
            Some(Act::About(id)) => self.open(cx, id),
            None => {
                if let Some(id) = event.clicked.and_then(|i| shown.get(i)) {
                    self.cursor = Some(id.clone());
                    if self.chosen.as_ref() != Some(id) {
                        cx.send(Command::Choose(id.clone()))
                    }
                }
            }
        }
    }

    fn grid(&mut self, ui: &mut Ui, cx: &mut Cx, mut page: Page, region: Rect, right: f32) -> GridEvent {
        let shown = self.order.shown.clone();
        let index: Vec<usize> = shown.iter().map(|v| cx.art.index(v).unwrap_or(usize::MAX)).collect();
        let voices = cx.state.library.voices.clone();
        let current = self.cursor.as_ref().and_then(|v| shown.iter().position(|x| x == v));
        let dim = ui.ease(Id::new("about-dim"), self.about.as_ref().is_some_and(|a| !a.closing), FLUID);
        let grid = Grid::new("Voices", shown.len())
            .columns(134.0, |w| w * 1.16)
            .gap(GAP)
            .pads([20.0, 6.0, 40.0, 6.0])
            .width(right - region.x + 6.0)
            .fade_edges([18.0, 0.0, 46.0, 0.0])
            .current(current)
            .keys(|i| index[i])
            .names(|i| voices.get(index[i]).map_or_else(String::new, |v| format!("{}, {}", v.info.name, v.info.tagline)));
        // Behind an open page, and while the colour belongs to nobody, the cards step back.
        let el = El::row().at(region.x, region.y).size(region.w, region.h).opacity((1.0 - 0.72 * dim) * (1.0 - 0.42 * page.stage.bare));
        let event = grid.show(ui, el, |ui, cell| self.card(ui, cx, &mut page, cell, &shown[cell.index], None));
        self.acted(cx, &mut page, &shown, &event);
        event
    }

    fn nothing(&mut self, ui: &mut Ui, cx: &mut Cx, at: Rect) {
        let t = ui.theme;
        let l = &cx.state.library;
        let none_yet = l.voices.is_empty();
        if none_yet && cx.state.revision == 0 {
            return waiting(ui, at);
        }
        let hearts = self.query == Query { favourites: true, sort: self.query.sort, ..Default::default() };
        let (title, line, button) = if none_yet {
            ("The voices are missing", "Install the app again to bring them back.", "Install again")
        } else if hearts {
            ("No favourites yet", "Press the heart on a card to keep a voice here.", "Show all voices")
        } else {
            ("No voice like that", "Try a name, or a word such as warm or bright.", "Show all voices")
        };
        ui.with(El::col().key("nothing").at(at.x, at.y).size(at.w, at.h).centered().gap(8.0), |ui| {
            ui.label(title, type_::TITLE);
            ui.add(El::text(line, type_::BODY.wrap().align(Align::Center)).color(t.soft).max_w(at.w - 40.0));
            ui.add(El::row().h(6.0));
            if Button::new(button).show(ui).clicked() {
                if none_yet { cx.act(&AppAction::Reinstall) } else { self.show_all(cx) }
            }
        });
    }

    /// The scroll bar is the pitch axis: every colour is where its voices are.
    fn rail(&self, ui: &mut Ui, cx: &Cx, grid: &GridEvent, at: Rect) {
        let shown = &self.order.shown;
        let Some(scroll) = grid.scroll.filter(|_| !shown.is_empty() && grid.max > 1.0) else { return };
        let id = ui.id("rail");
        let r = ui.response(id);
        let view = at.h / (grid.max + at.h);
        if r.pressed
            && let Some(p) = ui.pointer
        {
            let to = ((p.y - at.y) / at.h - view * 0.5) / (1.0 - view) * grid.max;
            ui.scroll(scroll, |s| s.glide_to(to, Motion::new(0.18, 1.0)));
            ui.animate();
        }
        let now = ui.time;
        let moved = ui.scroll(scroll, |s| now - s.moved < 0.7 && s.moved > 0.0);
        if moved {
            ui.wake_in(0.72)
        }
        let glow = ui.ease(id.with("glow"), moved || r.hovered || r.pressed, SMOOTH);
        let wide = ui.ease(id.with("wide"), r.hovered || r.pressed, SNAPPY);
        let x = ui.spring(id.with("x"), at.x, FLUID.px());
        // Many voices in a short bar: every pixel row needs one colour at most.
        let step = shown.len().div_ceil(72).max(1);
        let forms = shown.iter().step_by(step).filter_map(|v| cx.art.form(v));
        let colors: Vec<Color> = forms.map(|f| f.look.body.lerp(f.look.accent, 0.35).color()).collect();
        let mark = shown.iter().position(|i| self.chosen.as_ref() == Some(i)).map(|i| (i as f32 + 0.5) / shown.len() as f32);
        let (offset, max, accent) = (grid.offset, grid.max, ui.theme.accent);
        let el = El::canvas(at.w, at.h, move |p, r| {
            let w = 3.0 + 2.0 * wide;
            let n = colors.len().max(1);
            let line = rect(r.center().x - w * 0.5, r.y, w, r.h);
            p.with_clip(line, (w * 0.5).into(), [0.0; 4], |p| {
                // Pieces meet on whole device pixels, or their edges would show as lines.
                let k = p.scale();
                let edge = |i: usize| ((r.y + i as f32 * r.h / (n.max(2) - 1) as f32) * k).round() / k;
                for i in 0..n.max(2) - 1 {
                    let (a, b) = (colors[i.min(n - 1)], colors[(i + 1).min(n - 1)]);
                    let q = rect(line.x, edge(i), w, edge(i + 1) - edge(i));
                    p.quad(Quad::new(q, Fill::vertical(a.fade(0.55 + 0.45 * glow), b.fade(0.55 + 0.45 * glow))));
                }
            });
            let a = offset / max * (1.0 - view);
            // Rubber-banding squeezes the window against the end.
            let (y0, y1) = (a.clamp(0.0, 0.96), (a + view).clamp(0.04, 1.0));
            let tw = 9.0 + 3.0 * wide;
            let thumb = rect(r.center().x - tw * 0.5, r.y + y0 * r.h, tw, (y1 - y0) * r.h);
            let thumb = Quad::new(thumb, WHITE.alpha(0.06 + 0.08 * glow)).radius(tw * 0.5);
            p.quad(thumb.border(1.5, WHITE.alpha(0.45 + 0.40 * glow)));
            if let Some(m) = mark {
                let dot = rect(r.center().x - 3.5, r.y + m * r.h - 3.5, 7.0, 7.0);
                p.quad(Quad::new(dot.inset(-2.0), accent).radius(5.5));
                p.quad(Quad::new(dot, WHITE).radius(3.5));
            }
        });
        let el = el.key("rail").at(x, at.y).sense(Sense::DRAG.and(Sense::CLICK)).cursor(Cursor::Pointer);
        ui.add(el.access(Role::ScrollBar, "Scroll through the voices"));
    }

    // ---- hearing ----------------------------------------------------------------------------------

    fn keys(&mut self, ui: &mut Ui, cx: &mut Cx, hover: Option<VoiceId>) {
        let Some(id) = hover.or(self.cursor.clone()).filter(|_| !cx.covered) else { return };
        let plain = |c: char| move |k: &vc_ui::input::KeyPress| k.is_char(c) && k.mods.none() && !k.repeat;
        if ui.shortcut(plain('f')) {
            let on = !cx.state.library.favourites.contains(&id);
            cx.send(Command::Favourite(id.clone(), on));
        }
        if ui.shortcut(plain('p')) {
            play(cx, &id)
        }
        if ui.shortcut(plain('i')) {
            match &mut self.about {
                Some(a) => a.closing = true,
                None => self.open(cx, id),
            }
        }
        if ui.shortcut(|k| matches!(&k.key, Key::Character(c) if c == "/") || (k.is_char('f') && k.mods.command())) {
            self.find = true;
            ui.animate();
        }
    }

    /// Resting on a card plays the user's own sentence in that voice, unless they are live: then
    /// their microphone would pick it up.
    fn listen(&mut self, ui: &mut Ui, cx: &Cx, hover: Option<VoiceId>) {
        let s = cx.state;
        let may = s.library.sample.is_some() && !s.live.on && self.about.is_none();
        let now = ui.time;
        if self.rest.as_ref().map(|r| &r.0) != hover.as_ref() {
            if self.asked.take().is_some() {
                cx.send(Command::Pause);
            }
            self.rest = hover.map(|v| (v, now));
            if ui.pointer == self.pointer && !ui.on_keyboard() {
                self.unasked = ui.pointer
            }
        }
        self.pointer = ui.pointer;
        if self.unasked.is_some_and(|u| ui.pointer.is_none_or(|p| (p - u).length() > 3.0)) {
            self.unasked = None;
            if let Some(r) = &mut self.rest {
                r.1 = now
            }
        }
        if self.unasked.is_some() {
            return;
        }
        let Some((id, since)) = self.rest.clone().filter(|_| may && self.asked.is_none()) else { return };
        if now - since < DWELL {
            ui.wake_in(DWELL - (now - since) + 0.005);
        } else if heard(s, &id) != Some(Heard::Playing) {
            self.asked = Some(id.clone());
            cx.send(Command::Preview(id));
        }
    }

    // ---- one voice in full ------------------------------------------------------------------------

    fn open(&mut self, cx: &Cx, id: VoiceId) {
        let labelled = !Self::whole(cx.state) && cx.state.library.best.iter().any(|b| b.voice == id);
        self.about = Some(About { id, closing: false, origin: false, foot: if labelled { 32.0 } else { 46.0 } });
    }

    /// The card grows to the middle of the grid and shows everything about its voice.
    fn page(&mut self, ui: &mut Ui, cx: &mut Cx, stage: &mut Stage, region: Rect) {
        let Some(a) = &mut self.about else { return };
        let (id, closing, mut origin, foot) = (a.id.clone(), a.closing, a.origin, a.foot);
        let (Some(voice), Some(form)) = (cx.art.voice(&id).cloned(), cx.art.form(&id)) else {
            self.about = None;
            return;
        };
        let (w, h) = ((region.w - 28.0).min(520.0), (region.h - 30.0).min(630.0));
        let full = rect(region.x + (region.w - w) * 0.5, region.y + 4.0 + (region.h - 24.0 - h) * 0.4, w, h);
        let home = stage.homes.get(&id).copied().unwrap_or(full.inset(full.w * 0.3));
        let to = if closing { home } else { full };
        let sid = Id::new("about");
        let a4 = |r: Rect| [r.x, r.y, r.w, r.h];
        let [x, y, cw, ch] = ui.springs(sid, a4(home), a4(to), Motion::new(0.50, if closing { 0.95 } else { 0.82 }).px());
        let grown = ((cw - home.w) / (full.w - home.w).max(1.0)).clamp(0.0, 1.05);
        if closing && grown < 0.004 {
            self.about = None;
            ui.snap_spring(sid, a4(home), FLUID);
            ui.animate();
            return;
        }
        let at = rect(x, y, cw, ch);
        // Picked from here, the form leaves from here.
        stage.homes.insert(id.clone(), at);
        let outside = ui.add(El::row().key("about-outside").at(region.x, region.y).size(ui.size.x - region.x, region.h).sense(Sense::CLICK));
        let words = ((grown - 0.45) / 0.5).clamp(0.0, 1.0);
        let (shaders, look, pose) = (cx.art.shaders, form.look, Pose::default());
        // A longer text reaches up over the form, so the form steps back.
        let veil = ui.ease(Id::new("about-origin"), origin, FLUID).clamp(0.0, 1.0);
        let shade = look.room.color().alpha(0.84 * veil);
        let radius = RADIUS + 11.0 * grown.min(1.0);
        let el = El::col().key("about").at(at.x, at.y).size(at.w, at.h).radius(radius).clip().sense(Sense::CLICK.and(Sense::HOVER));
        let el = el.shadow(Shadow::new(BLACK.alpha(0.5 * grown.min(1.0)), 34.0, 18.0)).edge(WHITE.alpha(0.24), WHITE.alpha(0.06)).border_over();
        let el = el.paint(move |p, r| {
            shaders.paint_card(p, r, radius.into(), &look, form.seed, &pose);
            p.quad(Quad::new(r, shade).radius(radius))
        });
        let i = &voice.info;
        let own = cx.state.own_pitch;
        let mut close = outside.clicked();
        ui.with(el.access(Role::Dialog, format!("Details of {}", i.name)), |ui| {
            // Laid out for the full size from the start: it must not reflow while it grows.
            let el = El::col().key("text").pin([None, None, Some(0.0), Some(0.0)]).w(full.w).pads([0.0, 26.0, 22.0, 26.0]).gap(12.0);
            ui.with(el.opacity(words).shift(0.0, 22.0 * (1.0 - words)), |ui| {
                let hero = hero_of(&i.name);
                ui.with(El::col().w_full().gap(4.0), |ui| {
                    // Its place; the name itself is on its way there from the card, see below.
                    ui.add_as(sid.with("name"), El::text(i.name.clone(), hero).color(WHITE).opacity(0.0));
                    ui.add(El::text(i.about.clone(), type_::BODY.wrap()).color(WHITE.alpha(0.86)));
                });
                pitch_line(ui, i.pitch, own);
                ui.with(El::col().key(("facts", origin as usize)).w_full().gap(5.0), |ui| {
                    let mut fact = |k: &'static str, v: String| {
                        ui.with(El::row().key(k).w_full().gap(12.0).items(AlignItems::START), |ui| {
                            ui.add(El::text(k, type_::SMALL.weight(560.0)).color(WHITE.alpha(0.62)).w(62.0));
                            ui.add(El::text(v, type_::SMALL.wrap()).color(WHITE.alpha(0.92)).grow(1.0));
                        });
                    };
                    if origin {
                        fact("Source", sentence(&i.provenance.source));
                        fact("Consent", sentence(&i.provenance.consent));
                        fact("Licence", sentence(&i.provenance.license));
                        if !i.provenance.attribution.trim().is_empty() {
                            fact("Credit", sentence(&i.provenance.attribution))
                        }
                    } else {
                        fact("Pitch", format!("{}.", words::compared(i.pitch, own)));
                        fact("Sounds", format!("{}.", character(i)));
                        if known(&i.accent) {
                            fact("Accent", format!("{}. Yours stays as it is.", i.accent))
                        }
                    }
                });
                ui.with(El::row().w_full().gap(9.0).pads([4.0, 0.0, 0.0, 0.0]), |ui| {
                    let mine = self.chosen.as_ref() == Some(&id);
                    let label = if mine { "In use" } else { "Use this voice" };
                    if Button::new(label).key("use").selected(true).disabled(mine).show(ui).clicked() {
                        cx.send(Command::Choose(id.clone()));
                        close = true
                    }
                    let playing = heard(cx.state, &id) == Some(Heard::Playing);
                    let (l, ic) = if playing { ("Stop", icon::STOP) } else { ("Listen", icon::PLAY) };
                    if Button::new(l).key("play").icon(ic).show(ui).clicked() {
                        play(cx, &id)
                    }
                    let label = if origin { "How it sounds" } else { "Where it comes from" };
                    if Button::new(label).key("origin").kind(Kind::Plain).show(ui).clicked() {
                        origin = !origin
                    }
                });
            });
            // Name and form are what the card and the page have in common, so they do not leave.
            let there = ui.rect(sid.with("name"));
            // It has arrived before the words around it can be read.
            let g = (grown / 0.5).clamp(0.0, 1.0);
            let g = g * g * (3.0 - 2.0 * g);
            let up = if there.h > 0.0 { at.bottom() - (there.y - 22.0 * (1.0 - words)) } else { full.h * 0.36 };
            let small = type_::NAME.size / hero_of(&i.name).size;
            let (x, y) = (13.0 + (26.0 - 13.0) * g, at.h - (foot + (up - foot) * g));
            let el = El::row().key("name").at(x, y).scale(small + (1.0 - small) * g).origin(0.0, 0.0);
            ui.with(el, |ui| ui.add(El::text(i.name.clone(), hero_of(&i.name)).color(WHITE).access(Role::Heading, i.name.as_str())));
            let pin = El::row().key("top").pin([Some(12.0), Some(12.0), None, None]).opacity(words).gap(8.0);
            ui.with(pin, |ui| {
                let dark = || El::row().radius(17.0).bg(BLACK.alpha(0.24));
                let loved = cx.state.library.favourites.contains(&id);
                let ic = if loved { icon::HEART_FILLED } else { icon::HEART };
                ui.with(dark().key("heart"), |ui| {
                    if IconButton::new(ic, "Favourite").size(34.0).plain().show(ui).clicked() {
                        cx.send(Command::Favourite(id.clone(), !loved))
                    }
                });
                ui.with(dark().key("close"), |ui| close |= IconButton::new(icon::CLOSE, "Close").size(34.0).plain().show(ui).clicked());
            });
        });
        if let Some(a) = &mut self.about {
            (a.origin, a.closing) = (origin, a.closing || close)
        }
    }
}

/// The name on the page of a voice. A long one is set smaller.
fn hero_of(name: &str) -> TextStyle {
    TextStyle { size: if name.chars().count() > 16 { 34.0 } else { 46.0 }, ..type_::HERO }
}

/// Plays the user's sentence in a voice, or stops it. Without a sentence, asks for one.
pub(super) fn play(cx: &mut Cx, id: &VoiceId) {
    if cx.state.library.sample.is_none() {
        return cx.open(Dialog::Read);
    }
    let playing = heard(cx.state, id) == Some(Heard::Playing);
    cx.send(if playing { Command::Pause } else { Command::Preview(id.clone()) })
}

/// The library is being read: the places of the cards, without any motion.
fn waiting(ui: &mut Ui, at: Rect) {
    ui.add(El::row().key("waiting").at(at.x, at.y + 50.0).size(at.w, at.h - 50.0).access(Role::Status, "Loading voices").paint(|p, r| {
        let cols = ((r.w + 12.0) / 146.0).floor().max(1.0);
        let w = (r.w + 12.0) / cols - 12.0;
        for i in 0..(cols as usize * 6) {
            let (c, row) = (i % cols as usize, i / cols as usize);
            let at = rect(r.x + c as f32 * (w + 12.0), r.y + row as f32 * (w * 1.16 + 12.0), w, w * 1.16);
            p.quad(Quad::new(at, WHITE.alpha(0.05 * (1.0 - row as f32 * 0.17).max(0.0))).radius(RADIUS));
        }
    }));
}

pub(super) fn sentence(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() { "Not stated.".into() } else if s.ends_with('.') { s.into() } else { format!("{s}.") }
}

/// Some speakers of the corpus never said where they are from.
fn known(accent: &str) -> bool {
    !accent.is_empty() && accent != "Unknown"
}

/// Presentation and tone in one line: "Feminine, breathy and warm".
fn character(v: &vc_voice::VoiceInfo) -> String {
    let t = v.traits;
    let mut tone = Vec::new();
    for (is, word) in [(t.breath > 0.6, "breathy"), (t.grit > 0.6, "gritty"), (t.brightness > 0.6, "bright"), (t.brightness < 0.4, "warm")] {
        if is {
            tone.push(word)
        }
    }
    let mut parts = vec![words::presents(v.presents).to_string()];
    if !tone.is_empty() {
        parts.push(tone.join(" and "));
    }
    parts.join(", ")
}

/// The whole range of human pitch in its colours, with the range of this voice lit up.
pub(super) fn pitch_line(ui: &mut Ui, v: vc_voice::PitchRange, own: Option<vc_voice::PitchRange>) {
    use vc_ui::color::{hue_of_pitch, pitch_of_hz};
    let [low, mid, high] = [v.low, v.median, v.high].map(pitch_of_hz);
    let you = own.map(|o| pitch_of_hz(o.median));
    ui.add(El::row().key("pitch-line").w_full().h(if you.is_some() { 32.0 } else { 14.0 }).paint(move |p, r| {
        let (n, y) = (48, r.y + 7.0);
        for i in 0..n {
            let (a, b) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
            let c = |t: f32| Color::lch(0.72, 0.15, hue_of_pitch(t));
            let lit = if b > low && a < high { 1.0 } else { 0.22 };
            let (h, k) = (if lit == 1.0 { 7.0 } else { 3.0 }, p.scale());
            let x = |t: f32| ((r.x + t * r.w) * k).round() / k;
            p.quad(Quad::new(rect(x(a), y - h * 0.5, x(b) - x(a), h), Fill::Linear(vec2(0.0, 0.0), vec2(1.0, 0.0), c(a).fade(lit), c(b).fade(lit))).smooth(0.0));
        }
        let x = r.x + mid * r.w;
        p.quad(Quad::new(rect(x - 6.0, y - 6.0, 12.0, 12.0), WHITE).radius(6.0));
        if let Some(you) = you {
            let x = (r.x + you * r.w).clamp(r.x + 12.0, r.right() - 12.0);
            p.quad(Quad::new(rect(x - 0.75, y - 7.0, 1.5, 16.0), WHITE.alpha(0.85)));
            p.text_centered("You", &type_::SMALL.weight(600.0), rect(x - 20.0, y + 9.0, 40.0, 16.0), WHITE.alpha(0.85));
        }
    }));
}

pub(super) enum Act {
    Favourite(VoiceId, bool),
    Play(VoiceId),
    About(VoiceId),
}

pub(super) struct Card<'a> {
    pub id: &'a VoiceId,
    pub voice: &'a Voice,
    /// What kind of voice it is, in large letters. Then its name says the rest.
    pub label: Option<&'a str>,
    pub picked: bool,
    /// Its page is open: the card is over there.
    pub hidden: bool,
    /// Files are held over it.
    pub landing: bool,
    pub pose: Pose,
    pub scale: f32,
}

impl Card<'_> {
    pub fn ui(&self, ui: &mut Ui, cx: &mut Cx, cell: &Cell) -> Option<Act> {
        let (id, r) = (self.id, cell.response);
        let form = cx.art.form(id)?;
        let (l, seed) = (form.look, form.seed);
        let s = cx.state;
        // While one of its buttons is held down the card itself counts as left, but it is not.
        let on_it = ui.pointer.is_some_and(|p| r.rect.contains(p));
        let inside = ui.state(r.id.with("inside"), || false, |_, was: &mut bool| {
            *was = r.hovered || (*was && on_it);
            *was
        });
        let over = inside || self.landing || (r.focus_visible && !self.picked);
        let hover = ui.spring(r.id.with("hover"), over as u8 as f32, Motion::new(0.32, 0.70));
        let press = ui.spring(r.id.with("press"), r.pressed as u8 as f32, Motion::new(0.20, 0.8));
        let pick = ui.spring(r.id.with("pick"), self.picked as u8 as f32, Motion::new(0.36, 0.68));
        // Under the pointer the folds roll on a little, and roll back when it leaves.
        let roll = ui.spring(r.id.with("roll"), over as u8 as f32, Motion::new(1.5, 1.0).eps(0.004));
        let accent = l.accent.color();
        let gone = self.hidden;
        ui.restyle(|el| {
            let e = if gone { 0.0 } else { cell.enter.clamp(0.0, 1.0) };
            el.radius(RADIUS)
                .z((hover > 0.01) as i32 + 2 * (pick > 0.01) as i32)
                .opacity(e)
                .scale((0.86 + 0.14 * cell.enter) * (1.0 + 0.030 * hover - 0.035 * press))
                .shadow(Shadow::new(BLACK.alpha(0.30 + 0.16 * hover), 7.0 + 9.0 * hover, 4.0 + 6.0 * hover))
                .shadow(Shadow::new(accent.alpha(0.34 * pick.clamp(0.0, 1.0)), 17.0, 0.0))
                .edge(WHITE.alpha(0.20 + 0.16 * hover), WHITE.alpha(0.05))
                .border_over()
                .ring(-1.0)
        });
        let focus = ui.ease(r.id.with("focus"), r.focus_visible || self.landing, QUICK);
        let still = cx.art.portrait(ui, cx.gfx, id, cell.w * self.scale, cell.h * self.scale);
        // While the real voice is audible, nobody hears this one.
        let (art, pose) = (cx.art.shaders, if s.live.as_me { Pose::default() } else { self.pose });
        let heard = heard(s, id);
        let playing = heard == Some(Heard::Playing);
        let sing = ui.ease(r.id.with("sing"), playing, SMOOTH);
        ui.add(El::row().cover().paint(move |p, rect| paint(p, rect, art, still, &l, seed, [roll, pick, focus], &pose, accent)));
        let info = &self.voice.info;
        ui.with(El::col().pin([None, Some(12.0), Some(11.0), Some(13.0)]).gap(1.0), |ui| {
            if let Some(label) = self.label {
                let size = if cell.w < 165.0 { 16.5 } else { type_::TITLE.size };
                ui.add(El::text(label.to_string(), TextStyle { size, ..type_::TITLE }).color(WHITE).truncate());
                ui.add(El::text(info.name.clone(), type_::NAME.weight(540.0)).color(WHITE.alpha(0.86)).truncate());
                return;
            }
            ui.add(El::text(info.name.clone(), type_::NAME).color(WHITE).truncate());
            ui.add(El::text(info.tagline.clone(), type_::SMALL.width(90.0)).color(WHITE.alpha(0.80)).truncate());
        });

        let mut act = None;
        // Top right: the heart. Top left: what is going on, or what can be done.
        let loved = s.library.favourites.contains(id);
        if corner(ui, r.id.with("love"), loved || inside, false, |ui| glyph(ui, "Favourite", &format!("Favourite {}", info.name), if loved { icon::HEART_FILLED } else { icon::HEART }, loved)) == Some(true) {
            act = Some(Act::Favourite(id.clone(), !loved))
        }
        let loading = s.live.loading.as_ref() == Some(id) && s.live.on;
        let work = match heard {
            _ if loading => Some(None),
            Some(Heard::Preparing(x)) => Some(Some(x).filter(|x| *x > 0.0)),
            _ => None,
        };
        let playable = inside && (s.live.on || s.library.sample.is_none());
        let show = work.is_some() || playing || inside;
        let clicked = corner(ui, r.id.with("left"), show, true, |ui| {
            if let Some(x) = work {
                let el = El::row().key("work").size(28.0, 28.0).centered().radius(14.0).bg(BLACK.alpha(0.30));
                ui.with(el, |ui| Progress::new("Getting ready", x).ring(ui, 18.0));
                return false;
            }
            if playing {
                bars(ui, sing);
                return false;
            }
            glyph(ui, "About", &format!("About {}", info.name), icon::INFO, false)
        });
        if clicked == Some(true) {
            act = Some(Act::About(id.clone()))
        }
        // Resting on a card plays it; while that is not possible there is a button for it.
        if playable
            && corner_at(ui, r.id.with("play"), true, [None, Some(9.0), Some(12.0), None], |ui| {
                glyph(ui, "Listen", &format!("Listen to {}", info.name), icon::PLAY, false)
            }) == Some(true)
        {
            act = Some(Act::Play(id.clone()))
        }
        act
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(p: &mut Painter, at: Rect, art: VoiceArt, still: Option<vc_ui::scene::ImageId>, l: &Look, seed: u32, [roll, pick, focus]: [f32; 3], pose: &Pose, accent: Color) {
    match still {
        Some(image) if roll < 0.004 => p.image(image, at, RADIUS.into(), 1.0, WHITE),
        // Not made yet: its ground, for a frame or two.
        None => p.quad(Quad::new(at, l.room.lerp(l.deep, 0.5).color()).radius(RADIUS)),
        Some(_) => {
            let rolled = Pose { slow: 0.5 * roll, wave: 2.4 * roll, ..Default::default() };
            art.paint_card(p, at, RADIUS.into(), l, seed, &rolled)
        }
    }
    // The chosen card is the twin of the form on the stage and moves with it.
    if pick > 0.01 && (pose.live > 0.0 || pose.level > 0.0) {
        let twin = Pose { slow: pose.slow - 3.0, ..*pose };
        p.with_opacity(pick, |p| art.paint_card(p, at, RADIUS.into(), l, seed, &twin))
    }
    let k = pick.clamp(0.0, 1.2);
    if k > 0.01 {
        let out = 1.5 + 3.0 * k;
        p.quad(Quad::new(at.inset(-out), CLEAR).radius(RADIUS + out).border(2.0, accent.fade(k.min(1.0))))
    }
    // The card the keys are on. White, because the coloured ring means "chosen".
    if focus > 0.01 {
        let out = 2.0 + 5.5 * k.min(1.0);
        p.quad(Quad::new(at.inset(-out), CLEAR).radius(RADIUS + out).border(2.0, WHITE.alpha(focus)))
    }
}

/// Something small in a corner of a card that comes and goes.
fn corner<R>(ui: &mut Ui, id: Id, shown: bool, left: bool, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let side = if left { [Some(7.0), None, None, Some(7.0)] } else { [Some(7.0), Some(7.0), None, None] };
    corner_at(ui, id, shown, side, f)
}
fn corner_at<R>(ui: &mut Ui, id: Id, shown: bool, sides: [Option<f32>; 4], f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let show = ui.ease(id, shown, QUICK);
    if show < 0.01 {
        return None;
    }
    let el = El::row().key(id.0 as usize).pin(sides).opacity(show).scale(0.7 + 0.3 * show);
    Some(ui.with(el, f).1)
}

/// A small round button on a card. Returns true when it was pressed.
fn glyph(ui: &mut Ui, key: &'static str, name: &str, icon: vc_ui::icon::Icon, on: bool) -> bool {
    let id = ui.id(key);
    let h = ui.response(id);
    let pop = ui.spring(id.with("pop"), on as u8 as f32, Motion::new(0.38, 0.42));
    let lit = ui.ease(id.with("lit"), h.hovered, QUICK);
    let ink = if on { WHITE } else { WHITE.alpha(0.74 + 0.26 * lit) };
    let size = if on { 15.0 * (0.7 + 0.3 * pop) } else { 15.0 };
    let el = El::canvas(28.0, 28.0, move |p, r| p.icon(icon, r.center(), size, 2.1, ink)).key(key).radius(14.0);
    ui.add(el.bg(BLACK.alpha(0.20 + 0.16 * lit)).sense(Sense::CLICK).cursor(Cursor::Pointer).access(Role::Button, name));
    h.clicked()
}

/// Four bars that dance while a voice is played.
fn bars(ui: &mut Ui, k: f32) {
    let t = ui.time as f32;
    ui.animate();
    let el = El::canvas(28.0, 28.0, move |p, r| {
        for i in 0..4 {
            let h = 4.0 + 8.0 * k * (0.5 + 0.5 * (t * (7.0 + i as f32 * 1.7) + i as f32 * 1.9).sin());
            let at = rect(r.center().x - 7.0 + i as f32 * 4.0, r.center().y - h * 0.5, 2.4, h);
            p.quad(Quad::new(at, WHITE).radius(1.2));
        }
    });
    ui.add(el.key("bars").radius(14.0).bg(BLACK.alpha(0.30)).access(Role::Status, "Playing"));
}

/// Escape, in the order in which things lie on top of each other.
pub fn is_escape(k: &vc_ui::input::KeyPress) -> bool {
    k.is(NamedKey::Escape)
}
