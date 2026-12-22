//! The gallery: the approved scene (a stage with the chosen voice, a grid of forty, a side panel
//! that springs in) and a page with every control. The window, the screenshots, the tests and the
//! benchmark all run this same app.
pub mod voices;

use std::{collections::HashSet, ops::Range, rc::Rc};
use vc_ui::{
    input::{Cursor, Key, KeyCode, Mods, NamedKey},
    motion::pretend_speech,
    prelude::*,
    scene::ImageId,
    voice::{LOOK, Look, Pose, Traits, VoiceArt, look, rand01},
};
use voices::VOICES;

const RAIL: f32 = 44.0;
const PANEL: f32 = 300.0;
const GAP: f32 = 14.0;

pub struct Demo {
    art: VoiceArt,
    looks: Vec<Look>,
    /// Portraits, and the width they were made for.
    portraits: Vec<Option<(ImageId, u32)>>,
    pub selected: usize,
    /// Which naming this is; the one before is still on its way out.
    serial: usize,
    leaving: Option<(usize, usize)>,
    pub live: bool,
    monitor: bool,
    pub panel: bool,
    pub page: usize,
    query: String,
    /// Put the cursor into the search field.
    find: bool,
    filter: usize,
    hearts: HashSet<usize>,
    /// Pitch in semitones, then breath, grit and brightness as offsets.
    shape: [f32; 4],
    quality: usize,
    clean: bool,
    follow: bool,
    pub pose: Pose,
    kick: f32,
    awake: f64,
    frame: u64,
    // The studio page.
    peaks: Rc<[f32]>,
    head: f32,
    playing: bool,
    selection: Option<Range<f32>>,
    mic: usize,
    mics: Vec<String>,
    keys: [Option<Shortcut>; 3],
    gain: f32,
    take: usize,
    sheet: bool,
    note: String,
}

impl Demo {
    pub fn new(art: VoiceArt) -> Self {
        let looks = VOICES.iter().enumerate().map(|(i, v)| look(&v.traits, i as u32, 0.0)).collect();
        let peaks = (0..900).map(|i| {
            let t = i as f32 * 0.011;
            (pretend_speech(t) * (0.75 + 0.5 * rand01(i as u32, 3))).clamp(0.015, 1.0)
        });
        let combo = |code| Some(Shortcut { mods: Mods { ctrl: true, alt: true, ..Default::default() }, code });
        Self {
            art,
            looks,
            portraits: vec![None; VOICES.len()],
            selected: 25,
            serial: 0,
            leaving: None,
            live: false,
            monitor: false,
            panel: false,
            page: 0,
            query: String::new(),
            find: false,
            filter: 0,
            hearts: HashSet::from([25, 21]),
            shape: [0.0; 4],
            quality: 1,
            clean: true,
            follow: true,
            pose: Pose { slow: 3.0, presence: 1.0, ..Default::default() },
            kick: 0.0,
            awake: 0.0,
            frame: 0,
            peaks: peaks.collect(),
            head: 0.34,
            playing: false,
            selection: None,
            mic: 0,
            mics: ["Built-in microphone", "Studio interface", "Headset"].map(String::from).to_vec(),
            keys: [combo(KeyCode::KeyV), combo(KeyCode::KeyM), None],
            gain: 0.0,
            take: 1,
            sheet: false,
            note: String::new(),
        }
    }

    pub fn select(&mut self, i: usize, ui: &Ui) {
        if i == self.selected {
            return;
        }
        self.leaving = Some((self.serial, self.selected));
        self.serial += 1;
        self.selected = i;
        self.shape = [0.0; 4];
        self.kick = 1.0;
        self.awake = ui.time;
    }

    /// The chosen voice with the panel's changes applied.
    fn shaped(&self) -> Look {
        let t = VOICES[self.selected].traits;
        let add = |x: f32, d: f32| (x + d).clamp(0.0, 1.0);
        let [semitones, breath, grit, bright] = self.shape;
        let t =
            Traits { hz: t.hz, breath: add(t.breath, breath), grit: add(t.grit, grit), bright: add(t.bright, bright) };
        look(&t, self.selected as u32, semitones)
    }

    fn shown(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        let range = [0.0..999.0, 0.0..130.0, 130.0..190.0, 190.0..999.0][self.filter].clone();
        let hit = |i: &usize| {
            let v = &VOICES[*i];
            range.contains(&v.traits.hz)
                && (q.is_empty() || format!("{} {}", v.name, v.manner).to_lowercase().contains(&q))
        };
        (0..VOICES.len()).filter(hit).collect()
    }

    /// Moves the body on by one frame, and lets it come to rest when nobody needs it to move.
    fn breathe(&mut self, ui: &mut Ui) {
        let live = ui.ease(Id::new("live"), self.live, SMOOTH);
        let restless = ui.time - self.awake < 2.0 || self.live;
        let energy = ui.spring(Id::new("energy"), restless as u8 as f32, Motion::new(1.6, 1.0));
        if self.frame == ui.frame_number() {
            return;
        }
        self.frame = ui.frame_number();
        let dt = ui.dt;
        let heard = if self.live { pretend_speech(ui.time as f32) } else { 0.0 };
        let speed = if heard > self.pose.level { 30.0 } else { 9.0 };
        self.pose.level += (heard - self.pose.level) * (1.0 - (-dt * speed).exp());
        self.kick *= (-dt * 5.5).exp();
        if self.kick < 0.002 {
            self.kick = 0.0
        }
        if self.pose.level < 0.002 && !self.live {
            self.pose.level = 0.0
        }
        self.pose.live = live;
        self.pose.advance(dt, energy);
        if restless || self.kick > 0.0 || self.pose.level > 0.0 {
            ui.animate()
        }
        if self.playing {
            self.head += dt / 9.0;
            if self.head >= 1.0 {
                (self.head, self.playing) = (0.0, false)
            }
            ui.animate()
        }
    }
}

impl App for Demo {
    fn graphics_reset(&mut self, gfx: &mut Renderer) {
        self.art = VoiceArt::new(&mut gfx.gpu);
        self.portraits.fill(None);
    }

    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer) {
        self.breathe(ui);
        let to = self.shaped().pack();
        let now: [f32; LOOK] = ui.springs(Id::new("look"), to, to, Motion::new(0.55, 1.0).eps(0.0008));
        let look = Look::unpack(&now);
        ui.theme = look.theme();

        if ui.shortcut(|k| k.is(NamedKey::Space)) {
            self.live = !self.live
        }
        if ui.shortcut(|k| k.is_char('s') && k.mods.none()) {
            self.panel = !self.panel
        }
        if ui.shortcut(|k| matches!(&k.key, Key::Character(c) if c == "/") || (k.is_char('f') && k.mods.command())) {
            (self.page, self.find) = (0, true);
        }
        if ui.shortcut(|k| k.is(NamedKey::Escape)) {
            (self.panel, self.query) = (false, String::new());
        }

        // The stage: the body, its light, and where they go when the page changes.
        let size = ui.size;
        let stage = (size.x * 0.385).clamp(330.0, 560.0);
        let away = ui.spring(Id::new("away"), (self.page == 1) as u8 as f32, Motion::new(0.62, 0.86));
        let mix = |a: f32, b: f32| a + (b - a) * away;
        let radius = mix((size.y * 0.285).min(stage * 0.385), 62.0);
        let orb = Id::new("orb");
        let hold = ui.response(orb);
        let toward = match ui.pointer {
            Some(p) if hold.hovered => (p - hold.rect.center()) * 0.055,
            _ => Vec2::ZERO,
        };
        let [px, py] = ui.springs(orb.with("pull"), [0.0; 2], [toward.x, toward.y], Motion::new(0.7, 0.55).px());
        let press = ui.spring(orb.with("press"), hold.pressed as u8 as f32, Motion::new(0.32, 0.45));
        if hold.clicked() {
            self.live = !self.live;
            self.kick = 0.7;
        }
        let center = vec2(mix(stage * 0.5, 110.0), mix(58.0 + radius * 1.02, 118.0)) + vec2(px, py);
        let mut pose = self.pose;
        pose.level = (pose.level + self.kick * 0.5 * (1.0 - self.kick) * 2.4).min(1.2);
        let (art, r) = (self.art, radius * (1.0 - 0.05 * press));
        ui.add(El::row().key("room").cover().paint(move |p, rect| art.paint_room(p, rect, &look, &pose, center, r)));
        ui.add(El::row().key("body").cover().paint(move |p, _| art.paint_body(p, &look, &pose, center, r)));
        let touch = El::row().at(center.x - r * 0.9, center.y - r * 0.9).size(r * 1.8, r * 1.8).radius(r * 0.9);
        let label = if self.live { "Voice on. Click to stop" } else { "Voice off. Click to start" };
        ui.add_as(orb, touch.sense(Sense::CLICK).cursor(Cursor::Pointer).access(Role::Image, label));
        // The window is dragged by anything empty at the top.
        ui.add(El::row().key("handle").at(0.0, 0.0).size(size.x, ui.chrome.height).sense(Sense::WINDOW));

        self.words(ui, stage, away);
        let panel = ui.spring(
            Id::new("panel"),
            (self.panel && self.page == 0) as u8 as f32,
            Motion::new(0.46, 0.80).eps(0.0008),
        );
        // One page is gone before the other arrives; the body and the name carry the eye across.
        let step = |a: f32, b: f32| ((away - a) / (b - a)).clamp(0.0, 1.0);
        if step(0.0, 0.45) < 1.0 {
            self.voices(ui, gfx, stage, step(0.0, 0.45));
        }
        if step(0.5, 1.0) > 0.0 {
            self.studio(ui, step(0.5, 1.0));
        }
        if panel > 0.001 {
            self.side(ui, panel);
        }
        self.confirm(ui);
        caption_buttons(ui);
    }
}

impl Demo {
    fn words(&mut self, ui: &mut Ui, stage: f32, away: f32) {
        let t = ui.theme;
        let size = ui.size;
        let top = size.y - 226.0;
        for (serial, index, shown) in
            self.leaving.map(|(s, i)| (s, i, false)).into_iter().chain([(self.serial, self.selected, true)])
        {
            let id = Id::new("name").with(serial);
            let first = serial == 0 && ui.frame_number() < 3;
            let k = if first {
                ui.spring(id, 1.0, FLUID)
            } else {
                ui.presence(id, shown, Motion::new(0.50, 0.92)).unwrap_or(0.0)
            };
            if k <= 0.001 {
                if !shown {
                    self.leaving = None
                }
                continue;
            }
            let (o, d) = (k.clamp(0.0, 1.0), 1.0 - k);
            let shift = if shown { 34.0 * d } else { -26.0 * d };
            let v = &VOICES[index];
            // On the studio page the name moves up beside the small body.
            let (x, y) = (32.0 + (200.0 - 32.0) * away, top + (84.0 - top) * away);
            let small = 0.40 * away;
            let el = El::col().key(("name", serial)).at(x, y).w(stage - 40.0);
            ui.with(el.layer(o, 7.0 * d.abs()).shift(0.0, shift), |ui| {
                let hero = type_::HERO;
                let wide = ui.measure(v.name, &hero).x;
                let fit = ((stage - 60.0) / wide).min(1.0);
                let name =
                    El::text(v.name, TextStyle { size: hero.size * fit, ..hero }).origin(0.0, 0.0).scale(1.0 - small);
                ui.add(name.access(Role::Heading, v.name));
                let line = El::text(v.line, type_::BODY.wrap()).color(t.soft).max_w(stage - 70.0);
                ui.add(line.shift(2.0, 10.0 - (hero.size * fit + 4.0) * small));
            });
        }
        let el = El::row().key("actions").at(30.0, size.y - 74.0 + 90.0 * away).gap(9.0).opacity(1.0 - away);
        ui.with(el, |ui| {
            let (label, icon) = if self.live { ("Stop", icon::STOP) } else { ("Start", icon::PLAY) };
            if Button::new(label).icon(icon).primary().key("live").height(42.0).show(ui).clicked() {
                self.live = !self.live;
                self.kick = 0.8;
            }
            let narrow = stage < 372.0;
            let hear = if narrow {
                IconButton::new(icon::HEADPHONES, "Hear myself").size(42.0).selected(self.monitor).show(ui)
            } else {
                Button::new("Hear myself").icon(icon::HEADPHONES).selected(self.monitor).height(42.0).show(ui)
            };
            if hear.clicked() {
                self.monitor = !self.monitor;
                ui.toast(
                    if self.monitor { Tone::Good } else { Tone::Plain },
                    if self.monitor { "You hear the changed voice" } else { "Monitoring is off" },
                );
            }
            if Button::new("Shape").icon(icon::SLIDERS).selected(self.panel).height(42.0).show(ui).clicked() {
                self.panel = !self.panel
            }
        });
    }

    fn voices(&mut self, ui: &mut Ui, gfx: &mut Renderer, stage: f32, away: f32) {
        let t = ui.theme;
        let size = ui.size;
        let side = if self.panel { PANEL + GAP } else { 0.0 };
        let right = size.x - side - RAIL;
        let head = 52.0;
        // Everything here leaves together when the page turns.
        let page = El::row().key("voices").cover().opacity(1.0 - away).shift(70.0 * away, 0.0);
        ui.with(page, |ui| {
            let shown = self.shown();
            let current = shown.iter().position(|i| *i == self.selected);
            let hearts = self.hearts.clone();
            let mut heart = None;
            let mut fresh = 0;
            let (art, looks, portraits) = (self.art, &self.looks, &mut self.portraits);
            let selected = self.selected;
            let (pose, scale) = (self.pose, ui.scale);
            let moving_body = pose.live > 0.0 || pose.level > 0.0;
            let grid = Grid::new("Voices", shown.len())
                .columns(134.0, |w| w * 1.16)
                .gap(12.0)
                .pads([26.0, 6.0, 40.0, 6.0])
                .width(right - stage + 12.0)
                .fade_edges([24.0, 0.0, 46.0, 0.0])
                .current(current)
                .keys(|i| shown[i])
                .names(|i| format!("{}, {}", VOICES[shown[i]].name, VOICES[shown[i]].manner));
            let region = El::row().at(stage - 6.0, head).size(size.x - stage + 6.0, size.y - head);
            let event = grid.show(ui, region, |ui, cell| {
                let Some(&index) = shown.get(cell.index) else { return };
                let (v, l, r) = (&VOICES[index], looks[index], cell.response);
                let picked = index == selected;
                let over = r.hovered || (r.focus_visible && !picked);
                let hover = ui.spring(r.id.with("hover"), over as u8 as f32, Motion::new(0.32, 0.70));
                let press = ui.spring(r.id.with("press"), r.pressed as u8 as f32, Motion::new(0.20, 0.8));
                let pick = ui.spring(r.id.with("pick"), picked as u8 as f32, Motion::new(0.36, 0.68));
                // Under the pointer the folds roll on a little, and roll back when it leaves.
                let roll = ui.spring(r.id.with("roll"), over as u8 as f32, Motion::new(1.5, 1.0).eps(0.004));
                let radius = 19.0;
                let accent = l.accent.color();
                ui.restyle(|el| {
                    let e = cell.enter.clamp(0.0, 1.0);
                    el.radius(radius)
                        .z((hover > 0.01) as i32 + 2 * (pick > 0.01) as i32)
                        .opacity(e)
                        .scale((0.86 + 0.14 * cell.enter) * (1.0 + 0.030 * hover - 0.035 * press))
                        .shadow(Shadow::new(BLACK.alpha(0.30 + 0.16 * hover), 7.0 + 9.0 * hover, 4.0 + 6.0 * hover))
                        .shadow(Shadow::new(accent.alpha(0.34 * pick.clamp(0.0, 1.0)), 17.0, 0.0))
                        .edge(WHITE.alpha(0.20 + 0.16 * hover), WHITE.alpha(0.05))
                        .border_over()
                });
                let want = ((cell.w * scale) as u32).max(8);
                let slot = &mut portraits[index];
                let stale = slot.is_none_or(|(_, w)| w.abs_diff(want) > want / 10);
                if stale && fresh < 5 && (slot.is_none() || !r.hovered) {
                    fresh += 1;
                    if let Some((old, _)) = slot.take() {
                        gfx.gpu.remove_image(old)
                    }
                    let h = (cell.h * scale) as u32;
                    *slot = Some((art.bake_card(gfx, &l, index as u32, want, h), want));
                } else if stale {
                    ui.animate()
                }
                let still = *slot;
                ui.add(El::row().cover().paint(move |p, rect| {
                    if let (Some((image, _)), true) = (still, roll < 0.004) {
                        p.image(image, rect, radius.into(), 1.0, WHITE)
                    } else {
                        let rolled = Pose { slow: 0.5 * roll, wave: 2.4 * roll, ..Default::default() };
                        art.paint_card(p, rect, radius.into(), &l, index as u32, &rolled)
                    }
                    // The chosen card is the body's twin and moves with it.
                    if pick > 0.01 && moving_body {
                        let twin = Pose { slow: pose.slow - 3.0, ..pose };
                        p.with_opacity(pick, |p| art.paint_card(p, rect, radius.into(), &l, index as u32, &twin))
                    }
                    let k = pick.clamp(0.0, 1.2);
                    if k > 0.01 {
                        let out = 1.5 + 3.0 * k;
                        let ring = Quad::new(rect.inset(-out), CLEAR)
                            .radius(radius + out)
                            .border(2.0, accent.fade(k.min(1.0)));
                        p.quad(ring)
                    }
                }));
                let foot = El::col().pin([None, Some(12.0), Some(11.0), Some(13.0)]).gap(1.0);
                ui.with(foot, |ui| {
                    ui.add(El::text(v.name, type_::NAME).color(WHITE).truncate());
                    ui.add(El::text(v.manner, type_::SMALL).color(WHITE.alpha(0.80)).truncate());
                });
                let loved = hearts.contains(&index);
                let show = ui.ease(r.id.with("love"), loved || r.hovered, QUICK);
                if show > 0.01 {
                    let at = El::row()
                        .key("love")
                        .pin([Some(7.0), Some(7.0), None, None])
                        .opacity(show)
                        .scale(0.7 + 0.3 * show);
                    ui.with(at, |ui| {
                        let hid = ui.id("Favourite");
                        let h = ui.response(hid);
                        let pop = ui.spring(hid.with("pop"), loved as u8 as f32, Motion::new(0.38, 0.42));
                        let ink = if loved { WHITE } else { WHITE.alpha(if h.hovered { 0.95 } else { 0.70 }) };
                        let el = El::canvas(28.0, 28.0, move |p, r| {
                            let (glyph, s) = if loved {
                                (icon::HEART_FILLED, 15.0 * (0.7 + 0.3 * pop))
                            } else {
                                (icon::HEART, 15.0)
                            };
                            p.icon(glyph, r.center(), s, 2.1, ink)
                        });
                        let el =
                            el.key("Favourite").radius(14.0).bg(BLACK.alpha(0.18 + 0.14 * (h.hovered as u8 as f32)));
                        ui.add(
                            el.sense(Sense::CLICK)
                                .cursor(Cursor::Pointer)
                                .access(Role::Button, format!("Favourite {}", v.name)),
                        );
                        if h.clicked() {
                            heart = Some(index)
                        }
                    });
                }
            });
            if let Some(i) = heart
                && !self.hearts.remove(&i)
            {
                self.hearts.insert(i);
            }
            if let Some(i) = event.clicked.or(event.moved) {
                self.select(shown[i], ui)
            }

            if shown.is_empty() {
                let el = El::col().at(stage, 0.0).size(right - stage, size.y).centered().gap(8.0);
                ui.with(el, |ui| {
                    ui.label("No voice like that", type_::TITLE);
                    ui.add(El::text("Try a name, or a word such as warm or bright.", type_::BODY).color(t.soft));
                    ui.add(El::row().h(6.0));
                    if Button::new("Show all voices").show(ui).clicked() {
                        (self.query, self.filter) = (String::new(), 0);
                    }
                });
            }

            // The bar floats over the grid; the grid fades out underneath it.
            let bar = El::row().key("bar").at(stage, 17.0).w(right - stage).gap(10.0);
            ui.with(bar, |ui| {
                ui.with(El::row().grow(1.0).key("field"), |ui| {
                    if std::mem::take(&mut self.find) {
                        let field = TextField::id(ui, "Search voices");
                        ui.set_focus(Some(field));
                    }
                    TextField::search("Search voices").hint("/").show(ui, &mut self.query);
                });
                if right - stage > 470.0 {
                    ui.with(El::row().w(248.0), |ui| {
                        Segmented::new("Pitch", &["All", "Deep", "Middle", "High"]).show(ui, &mut self.filter)
                    });
                }
                if IconButton::new(icon::WAVES, "Studio and settings").size(36.0).show(ui).clicked() {
                    self.page = 1
                }
            });
            self.rail(ui, right + 14.0, &event, &shown);
        });
    }

    /// The scroll bar is the pitch axis: every colour is where its voices are.
    fn rail(&self, ui: &mut Ui, x: f32, grid: &GridEvent, shown: &[usize]) {
        let Some(scroll) = grid.scroll.filter(|_| !shown.is_empty() && grid.max > 1.0) else { return };
        let (top, h) = (86.0, ui.size.y - 86.0 - 40.0);
        let id = ui.id("rail");
        let r = ui.response(id);
        if r.pressed
            && let Some(p) = ui.pointer
        {
            let view = h / (grid.max + h);
            let to = ((p.y - top) / h - view * 0.5) / (1.0 - view) * grid.max;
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
        let x = ui.spring(id.with("x"), x, FLUID.px());
        let colors: Vec<Color> =
            shown.iter().map(|i| self.looks[*i].body.lerp(self.looks[*i].accent, 0.35).color()).collect();
        let mark = shown.iter().position(|i| *i == self.selected).map(|i| (i as f32 + 0.5) / shown.len() as f32);
        let (offset, max) = (grid.offset, grid.max);
        let accent = ui.theme.accent;
        let el = El::canvas(22.0, h, move |p, r| {
            let w = 3.0 + 2.0 * wide;
            let n = colors.len();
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
            let view = r.h / (max + r.h);
            let (a, b) = (offset / max * (1.0 - view), view);
            // Rubber-banding squeezes the window against the end.
            let (y0, y1) = ((a).clamp(0.0, 1.0 - 0.04), (a + b).clamp(0.04, 1.0));
            let tw = 9.0 + 3.0 * wide;
            let thumb = rect(r.center().x - tw * 0.5, r.y + y0 * r.h, tw, (y1 - y0) * r.h);
            p.quad(
                Quad::new(thumb, WHITE.alpha(0.06 + 0.08 * glow))
                    .radius(tw * 0.5)
                    .border(1.5, WHITE.alpha(0.45 + 0.40 * glow)),
            );
            if let Some(m) = mark {
                let y = r.y + m * r.h;
                let dot = rect(r.center().x - 3.5, y - 3.5, 7.0, 7.0);
                p.shadow(dot, 3.5.into(), Shadow::new(accent.alpha(0.8), 5.0, 0.0));
                p.quad(Quad::new(dot, WHITE).radius(3.5));
            }
        });
        ui.add(
            el.key("rail")
                .at(x, top)
                .sense(Sense::DRAG.and(Sense::CLICK))
                .cursor(Cursor::Pointer)
                .access(Role::ScrollBar, "Pitch axis"),
        );
    }

    fn side(&mut self, ui: &mut Ui, k: f32) {
        let t = ui.theme;
        let size = ui.size;
        let glass = t.glass(0.0);
        let x = size.x - (PANEL + GAP) * k;
        let el = El::col().key("side").at(x, GAP).size(PANEL, size.y - 2.0 * GAP).radius(26.0).glass(glass);
        let el = el
            .shadow(Shadow::new(BLACK.alpha(0.42 * k.clamp(0.0, 1.0)), 26.0, 12.0))
            .pads([16.0, 20.0, 16.0, 20.0])
            .gap(13.0);
        ui.with(el.sense(Sense::CLICK).access(Role::Group, "Shape"), |ui| {
            // Rows arrive one after the other.
            let row = |ui: &mut Ui, i: usize| {
                let on = ui.spring_from(Id::new("side-row").with(i), 0.0, 1.0, Motion::new(0.42, 0.85).stagger(2 * i));
                El::col().key(("row", i)).w_full().opacity(on.clamp(0.0, 1.0)).shift(26.0 * (1.0 - on), 0.0)
            };
            ui.with(El::row().w_full().between(), |ui| {
                ui.add(El::text(format!("Shape {}", VOICES[self.selected].name), type_::TITLE).truncate());
                if IconButton::new(icon::CLOSE, "Close").size(32.0).show(ui).clicked() {
                    self.panel = false
                }
            });
            let mut touched = false;
            let signed = |v: f32| if v.abs() < 0.005 { "0".into() } else { format!("{:+.0}", v * 100.0) };
            let el = row(ui, 0);
            ui.with(el, |ui| {
                let s = Slider::new("Pitch", -12.0..=12.0).home(0.0).step(0.5).ends("Lower", "Higher");
                touched |= s
                    .format(|v| if v.abs() < 0.05 { "0 st".into() } else { format!("{v:+.1} st") })
                    .show(ui, &mut self.shape[0]);
            });
            for (i, (label, low, high)) in
                [("Breath", "Dry", "Airy"), ("Grit", "Smooth", "Rough"), ("Brightness", "Dark", "Bright")]
                    .into_iter()
                    .enumerate()
            {
                let el = row(ui, i + 1);
                ui.with(el, |ui| {
                    let s = Slider::new(label, -1.0..=1.0).home(0.0).ends(low, high).format(signed);
                    touched |= s.show(ui, &mut self.shape[i + 1])
                });
            }
            if touched {
                self.awake = ui.time
            }
            let el = row(ui, 4).gap(8.0);
            ui.with(el, |ui| {
                ui.add(El::text("Quality", type_::LABEL));
                Segmented::new("Quality", &["Fastest", "Balanced", "Best"]).show(ui, &mut self.quality);
            });
            let el = row(ui, 5).gap(12.0).pads([3.0, 0.0, 0.0, 0.0]);
            ui.with(el, |ui| {
                Toggle::new("Clean up my microphone").help("Removes room noise and hum").show(ui, &mut self.clean);
                Toggle::new("Match my pitch").help("Moves your voice to theirs").show(ui, &mut self.follow);
            });
            ui.add(El::spacer());
            ui.with(El::row().w_full().between(), |ui| {
                let hz = VOICES[self.selected].traits.hz * 2f32.powf(self.shape[0] / 12.0);
                let hz = ui.spring(Id::new("hz"), hz, Motion::new(0.5, 1.0).eps(0.3));
                ui.add(El::text(format!("{hz:.0} Hz"), type_::LABEL.tabular()).color(t.soft));
                let same = self.shape == [0.0; 4];
                if Button::new("Reset").height(34.0).disabled(same).show(ui).clicked() {
                    self.shape = [0.0; 4]
                }
            });
        });
    }

    fn studio(&mut self, ui: &mut Ui, k: f32) {
        let t = ui.theme;
        let size = ui.size;
        let back = El::row().key("studio-bar").at(size.x - 24.0 - 150.0 - ui.chrome.trailing, 17.0).opacity(k);
        ui.with(back, |ui| {
            if Button::new("Back to voices").show(ui).clicked() {
                self.page = 0
            }
        });
        let el =
            El::col().key("studio").at(0.0, 196.0).size(size.x, size.y - 196.0).opacity(k).shift(0.0, 60.0 * (1.0 - k));
        ui.scroll_y(el.fade_edges([22.0, 0.0, 40.0, 0.0]).pads([22.0, 30.0, 44.0, 30.0]), |ui| {
            let card = |i: usize| {
                El::col()
                    .key(("card", i))
                    .grow(1.0)
                    .pad(18.0)
                    .gap(13.0)
                    .radius(22.0)
                    .bg(t.surface.fade(0.75))
                    .edge(WHITE.alpha(0.10), WHITE.alpha(0.03))
            };
            let columns = El::row().w_full().gap(14.0).items(AlignItems::STRETCH);
            ui.with(columns, |ui| {
                ui.with(card(0), |ui| {
                    ui.with(El::row().w_full().between(), |ui| {
                        ui.label("Last take", type_::NAME);
                        ui.add(
                            El::text(format!("{:.1} s of 9.0 s", self.head * 9.0), type_::SMALL.tabular())
                                .color(t.soft),
                        );
                    });
                    let wave =
                        Waveform::new("Take", self.peaks.clone()).playhead(self.head).selection(self.selection.clone());
                    match wave.show(ui) {
                        Some(WaveformEvent::Seek(x)) => self.head = x,
                        Some(WaveformEvent::Select(s)) => self.selection = s,
                        None => {}
                    }
                    ui.with(El::row().gap(8.0), |ui| {
                        let (l, i) = if self.playing { ("Pause", icon::PAUSE) } else { ("Play", icon::PLAY) };
                        if Button::new(l).icon(i).key("play").show(ui).clicked() {
                            self.playing = !self.playing
                        }
                        let trim = Button::new("Trim to selection").disabled(self.selection.is_none()).show(ui);
                        if trim.clicked() {
                            self.selection = None;
                            ui.toast_with(Tone::Good, "Trimmed the take", Some("Undo"));
                        }
                    });
                });
                ui.with(card(1), |ui| {
                    ui.label("Convert a file", type_::NAME);
                    let (r, files) = DropZone::new("Drop a recording here", "or click to choose one").show(ui);
                    if let Some(f) = files.first() {
                        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        ui.toast(Tone::Good, format!("Converting {name}"));
                    }
                    if r.clicked() {
                        ui.toast(Tone::Plain, "The app would open a file dialog now")
                    }
                });
            });
            ui.with(El::row().w_full().gap(14.0).items(AlignItems::STRETCH).margins([14.0, 0.0, 0.0, 0.0]), |ui| {
                ui.with(card(2), |ui| {
                    ui.label("Microphone", type_::NAME);
                    if Dropdown::new("Input", &self.mics).show(ui, &mut self.mic) {
                        ui.toast(Tone::Good, format!("Listening to {}", self.mics[self.mic]));
                    }
                    let level = self.pose.level * (1.0 + self.gain / 24.0).clamp(0.0, 2.0);
                    LevelMeter::new("Input level", level).show(ui);
                    Slider::new("Gain", -12.0..=12.0)
                        .home(0.0)
                        .step(0.5)
                        .format(|v| format!("{v:+.1} dB"))
                        .show(ui, &mut self.gain);
                });
                ui.with(card(3), |ui| {
                    ui.label("Shortcuts", type_::NAME);
                    for (label, k) in ["Voice on or off", "Mute", "Hear myself"].into_iter().zip(&mut self.keys) {
                        KeyCapture::new(label).show(ui, k);
                    }
                    TextField::new("Preset name").placeholder("Name this preset").show(ui, &mut self.note);
                });
                ui.with(card(4), |ui| {
                    ui.label("Voices on this computer", type_::NAME);
                    ui.paragraph("Forty voices are ready. Two more are on their way.");
                    Progress::new("Installing", 0.62).show(ui);
                    if self.playing {
                        Progress::new("Preparing", None).show(ui);
                    }
                    ui.with(El::row().gap(8.0).wrap(), |ui| {
                        Progress::new("Ring", 0.62).ring(ui, 26.0);
                        if Button::new("Remove all").kind(Kind::Plain).show(ui).clicked() {
                            self.sheet = true
                        }
                        if Button::new("Say something").show(ui).clicked() {
                            ui.toast(Tone::Warn, "Headphones were unplugged")
                        }
                    });
                });
            });
            // A list of any length costs what fits on the screen.
            ui.with(
                El::col()
                    .key(("card", 5))
                    .w_full()
                    .margins([14.0, 0.0, 0.0, 0.0])
                    .pads([16.0, 8.0, 8.0, 8.0])
                    .gap(6.0)
                    .radius(22.0)
                    .bg(t.surface.fade(0.75))
                    .edge(WHITE.alpha(0.10), WHITE.alpha(0.03)),
                |ui| {
                    ui.with(El::row().w_full().between().pads([0.0, 10.0, 0.0, 10.0]), |ui| {
                        ui.label("Earlier takes", type_::NAME);
                        ui.add(El::text("1,000 kept on this computer", type_::SMALL).color(t.soft));
                    });
                    let rows =
                        Grid::list("Takes", 1000, 40.0).pads([2.0, 0.0, 6.0, 0.0]).fade_edges([10.0, 0.0, 22.0, 0.0]);
                    let rows = rows.current(Some(self.take)).width(size.x - 76.0);
                    let looks = &self.looks;
                    let event = rows.show(ui, El::row().w_full().h((size.y - 196.0 - 560.0).max(172.0)), |ui, cell| {
                        let i = cell.index;
                        let voice = i * 7 % VOICES.len();
                        let r = cell.response;
                        let hover = ui.ease(r.id.with("hover"), r.hovered, QUICK);
                        let pick = ui.ease(r.id.with("pick"), cell.current, SNAPPY);
                        let color = looks[voice].accent.color();
                        ui.restyle(|el| {
                            el.radius(11.0).bg(WHITE.alpha(0.05 * hover + 0.09 * pick)).pad_xy(10.0, 0.0).gap(12.0)
                        });
                        ui.add(El::canvas(10.0, 10.0, move |p, r| p.quad(Quad::new(r, color).radius(5.0))));
                        ui.add(El::text(format!("Take {}", 1000 - i), type_::LABEL).w(110.0));
                        ui.add(El::text(VOICES[voice].name, type_::LABEL).color(t.soft).grow(1.0));
                        let seconds = 3 + i * 37 % 200;
                        let length = format!("{}:{:02}", seconds / 60, seconds % 60);
                        ui.add(El::text(length, type_::SMALL.tabular()).color(t.soft));
                    });
                    if let Some(i) = event.clicked.or(event.moved) {
                        self.take = i
                    }
                },
            );
        });
        if ui.toast_action("Undo") {
            self.selection = Some(0.2..0.6)
        }
    }

    fn confirm(&mut self, ui: &mut Ui) {
        Sheet::new("Remove every voice?").show(ui, &mut self.sheet, |ui, close| {
            ui.paragraph("The forty voices leave this computer. Your recordings and presets stay. You can install the voices again at any time.");
            ui.with(El::row().w_full().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
                ui.add(El::spacer());
                *close |= Button::new("Keep them").show(ui).clicked();
                if Button::new("Remove").primary().show(ui).clicked() {
                    ui.toast(Tone::Good, "Removed forty voices");
                    *close = true
                }
            });
        });
    }
}
