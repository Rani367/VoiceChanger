//! Scripted use of the widgets and of the gallery, on a clock that only moves when told.
#[path = "../examples/demo/mod.rs"]
mod demo;
use demo::{Demo, voices::VOICES};
use vc_ui::{
    app::App,
    input::{Button as Press, Event, Key, KeyCode, KeyPress, Mods, NamedKey},
    motion::ScrollPhase,
    prelude::*,
    testing::Harness,
    voice::{Pose, VoiceArt, look},
};

/// One of each control in a column.
#[derive(Default)]
struct Controls {
    clicks: u32,
    on: bool,
    pick: usize,
    value: f32,
    text: String,
    choice: usize,
    keys: Option<Shortcut>,
    sheet: bool,
    behind: u32,
    files: Vec<std::path::PathBuf>,
    frames: u32,
}

impl App for Controls {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        self.frames += 1;
        let options = ["One", "Two", "Three"].map(String::from);
        ui.with(El::col().pad(20.0).gap(14.0).w(420.0), |ui| {
            if Button::new("Press me").show(ui).clicked() {
                self.clicks += 1
            }
            Toggle::new("Clean up").show(ui, &mut self.on);
            Segmented::new("Quality", &["Fast", "Even", "Best"]).show(ui, &mut self.pick);
            Slider::new("Pitch", -12.0..=12.0).home(0.0).step(0.5).show(ui, &mut self.value);
            TextField::search("Find").show(ui, &mut self.text);
            Dropdown::new("Input", &options).show(ui, &mut self.choice);
            KeyCapture::new("Mute").show(ui, &mut self.keys);
            self.files.extend(DropZone::new("Drop", "here").show(ui).1);
            if Button::new("Ask").show(ui).clicked() {
                self.sheet = true
            }
            if Button::new("Behind").show(ui).clicked() {
                self.behind += 1
            }
        });
        Sheet::new("Sure?").show(ui, &mut self.sheet, |ui, close| {
            *close |= Button::new("Yes").show(ui).clicked();
            Button::new("No").show(ui);
        });
    }
}

fn controls() -> (Harness, Controls) {
    let mut h = Harness::headless(700.0, 760.0, 2.0).expect("a GPU");
    let mut c = Controls::default();
    h.run(&mut c, 0.1);
    (h, c)
}

fn command(c: char) -> KeyPress {
    let mac = cfg!(target_os = "macos");
    KeyPress::typed(c).with(Mods { logo: mac, ctrl: !mac, ..Default::default() })
}

#[test]
fn pointer_reaches_every_control() {
    let (mut h, mut c) = controls();
    h.click(&mut c, "Press me");
    h.click(&mut c, "Clean up");
    h.click(&mut c, "Best");
    assert_eq!((c.clicks, c.on, c.pick), (1, true, 2));
    // A press that ends elsewhere is not a click.
    let r = h.rect("Press me");
    h.drag(&mut c, r.center(), r.center() + vec2(300.0, 0.0));
    assert_eq!(c.clicks, 1);
}

#[test]
fn slider_drags_finely_sticks_home_and_resets() {
    let (mut h, mut c) = controls();
    let r = h.rect("Pitch");
    h.drag(&mut c, r.center(), r.center() + vec2(60.0, 0.0));
    let coarse = c.value;
    assert!(coarse > 3.0 && coarse < 4.5, "{coarse}");
    // Shift moves an eighth as far.
    let run = r.w - 26.0;
    let thumb = vec2(r.x + 13.0 + (coarse + 12.0) / 24.0 * run, r.center().y);
    h.event(Event::Mods(Mods { shift: true, ..Default::default() }));
    h.drag(&mut c, thumb, thumb + vec2(60.0, 0.0));
    h.event(Event::Mods(Mods::default()));
    assert!((c.value - coarse) > 0.2 && (c.value - coarse) < 0.7, "{}", c.value - coarse);
    h.event(Event::Key(KeyPress::named(NamedKey::ArrowRight)));
    let before = c.value;
    h.frame(&mut c);
    assert!((c.value - before - 0.5).abs() < 1e-4);
    // Double click.
    h.run(&mut c, 0.6);
    h.click_at(&mut c, r.center() + vec2(-90.0, 0.0));
    h.click_at(&mut c, r.center() + vec2(-90.0, 0.0));
    assert_eq!(c.value, 0.0);
}

#[test]
fn keyboard_alone_is_enough() {
    let (mut h, mut c) = controls();
    h.key(&mut c, NamedKey::Tab);
    h.key(&mut c, NamedKey::Space);
    h.key(&mut c, NamedKey::Tab);
    h.key(&mut c, NamedKey::Enter);
    h.key(&mut c, NamedKey::Tab);
    h.key(&mut c, NamedKey::ArrowRight);
    assert_eq!((c.clicks, c.on, c.pick), (1, true, 1));
    // The menu opens, moves and picks.
    for _ in 0..3 {
        h.key(&mut c, NamedKey::Tab);
    }
    h.key(&mut c, NamedKey::Enter);
    h.key(&mut c, NamedKey::ArrowDown);
    h.key(&mut c, NamedKey::ArrowDown);
    h.key(&mut c, NamedKey::Enter);
    assert_eq!(c.choice, 2);
}

#[test]
fn text_field_edits_selects_undoes_and_composes() {
    let (mut h, mut c) = controls();
    h.click(&mut c, "Find");
    h.type_text(&mut c, "warm voices");
    assert_eq!(c.text, "warm voices");
    let word = Mods { alt: cfg!(target_os = "macos"), ctrl: !cfg!(target_os = "macos"), ..Default::default() };
    h.event(Event::Key(KeyPress::named(NamedKey::Backspace).with(word)));
    h.frame(&mut c);
    assert_eq!(c.text, "warm ");
    h.event(Event::Key(command('z')));
    h.frame(&mut c);
    assert_ne!(c.text, "warm ");
    h.event(Event::Key(command('a')));
    h.type_text(&mut c, "x");
    assert_eq!(c.text, "x");
    // An input method shows its work in progress, but only the result counts.
    h.event(Event::Preedit("こえ".into(), Some((0, 6))));
    let wants = h.frame(&mut c);
    assert_eq!(c.text, "x");
    assert!(wants.ime.is_some_and(|r| r.w > 1.0));
    h.event(Event::Preedit(String::new(), None));
    h.event(Event::Commit("声".into()));
    h.frame(&mut c);
    assert_eq!(c.text, "x声");
    h.click(&mut c, "Clear");
    assert_eq!(c.text, "");
}

#[test]
fn a_shortcut_is_recorded_only_with_a_modifier() {
    let (mut h, mut c) = controls();
    h.click(&mut c, "Mute: none");
    let m = KeyPress { code: Some(KeyCode::KeyM), ..KeyPress::typed('m') };
    h.event(Event::Key(m.clone()));
    h.frame(&mut c);
    assert_eq!(c.keys, None);
    let mods = Mods { ctrl: true, alt: true, ..Default::default() };
    h.event(Event::Key(m.with(mods)));
    h.frame(&mut c);
    assert_eq!(c.keys, Some(Shortcut { mods, code: KeyCode::KeyM }));
}

#[test]
fn a_sheet_keeps_the_pointer_and_the_keyboard() {
    let (mut h, mut c) = controls();
    let behind = h.rect("Behind").center();
    h.click(&mut c, "Ask");
    h.run(&mut c, 0.8);
    for _ in 0..5 {
        h.key(&mut c, NamedKey::Tab);
        let at = h.ui.rect(h.ui.focused().expect("focus")).center();
        assert!(h.rect("Sure?").contains(at));
    }
    // A screen reader gets the sheet and nothing else, and its tree has no loose ends.
    let nodes = h.ui.access_tree("Window").nodes;
    let has = |name: &str| nodes.iter().any(|n| n.1.label() == Some(name));
    assert!(has("Sure?") && has("Yes") && has("Window") && !has("Behind") && h.ui.covered());
    let known = |id: &accesskit::NodeId| nodes.iter().any(|n| n.0 == *id);
    assert!(nodes.iter().all(|n| n.1.children().iter().all(known)));
    h.click_at(&mut c, behind);
    assert_eq!((c.behind, c.sheet), (0, false), "a click outside closes it and does nothing else");
    h.run(&mut c, 0.8);
    h.click_at(&mut c, behind);
    assert_eq!(c.behind, 1);
    assert!(h.ui.access_tree("Window").nodes.iter().any(|n| n.1.label() == Some("Behind")) && !h.ui.covered());
}

#[test]
fn dropped_files_arrive() {
    let (mut h, mut c) = controls();
    let at = h.rect("Drop. here").center();
    h.event(Event::FilesOver(vec!["a.wav".into()]));
    h.move_to(at.x, at.y);
    h.frame(&mut c);
    h.event(Event::FileDrop("a.wav".into()));
    h.settle(&mut c, 600).expect("rests");
    assert_eq!(c.files, [std::path::PathBuf::from("a.wav")]);
}

#[test]
fn screen_readers_get_roles_values_and_actions() {
    let (mut h, mut c) = controls();
    let tree = h.ui.access_tree("Test");
    let node =
        |label: &str| tree.nodes.iter().find(|n| n.1.label() == Some(label)).unwrap_or_else(|| panic!("{label}"));
    assert_eq!(node("Press me").1.role(), Role::Button);
    assert_eq!(node("Clean up").1.role(), Role::Switch);
    assert_eq!(node("Pitch").1.numeric_value(), Some(0.0));
    let ask = |id, action, data| {
        Event::Access(accesskit::ActionRequest { action, target_tree: accesskit::TreeId::ROOT, target_node: id, data })
    };
    let (press, pitch) = (node("Press me").0, node("Pitch").0);
    h.event(ask(press, accesskit::Action::Click, None));
    h.event(ask(pitch, accesskit::Action::SetValue, Some(accesskit::ActionData::NumericValue(3.0))));
    h.frame(&mut c);
    assert_eq!((c.clicks, c.value), (1, 3.0));
    // Every child exists and the root holds them all.
    let ids: Vec<_> = tree.nodes.iter().map(|n| n.0).collect();
    assert!(tree.nodes.iter().flat_map(|n| n.1.children()).all(|c| ids.contains(c)));
}

fn gallery(w: f32, h: f32) -> (Harness, Demo) {
    let mut gpu = Gpu::headless().expect("a GPU");
    let art = VoiceArt::new(&mut gpu);
    let (mut h, mut d) = (Harness::new(gpu, w, h, 1.0), Demo::new(art));
    h.run(&mut d, 1.0);
    (h, d)
}

#[test]
fn the_gallery_comes_to_rest_and_stays_there() {
    let (mut h, mut d) = gallery(1240.0, 800.0);
    h.settle(&mut d, 1200).expect("rests after opening");
    let wants = h.last.expect("a frame");
    assert_eq!((wants.frame, wants.at), (false, None), "nothing is scheduled either");
    d.select(4, &h.ui);
    h.click(&mut d, "Shape");
    h.settle(&mut d, 1200).expect("rests after a change");
    assert_eq!(h.ui.names().iter().filter(|n| n.starts_with("Ruben, ")).count(), 1, "the chosen card is in view");
}

#[test]
fn arrows_move_through_the_grid_and_the_view_follows() {
    let (mut h, mut d) = gallery(1240.0, 800.0);
    for _ in 0..40 {
        h.key(&mut d, NamedKey::Tab);
        if h.ui.focused().is_some_and(|f| h.ui.rect(f).center() == h.rect("Saoirse, Lilting").center()) {
            break;
        }
    }
    let from = d.selected;
    h.key(&mut d, NamedKey::ArrowRight);
    assert_eq!(d.selected, from + 1);
    h.key(&mut d, NamedKey::End);
    assert_eq!(d.selected, VOICES.len() - 1);
    h.run(&mut d, 1.0);
    let r = h.rect("Pip, Tiny");
    assert!(r.y > 60.0 && r.bottom() < 800.0, "{r:?}");
}

#[test]
fn scrolling_past_the_end_springs_back() {
    let (mut h, mut d) = gallery(1240.0, 800.0);
    h.move_to(800.0, 400.0);
    h.event(Event::Scroll(vec2(0.0, 0.0), ScrollPhase::Begin));
    for _ in 0..60 {
        h.event(Event::Scroll(vec2(0.0, -40.0), ScrollPhase::Move));
        h.frame(&mut d);
    }
    let stretched = h.rect("Osgood, Cavernous").y;
    h.event(Event::Scroll(vec2(0.0, 0.0), ScrollPhase::End));
    h.run(&mut d, 1.2);
    let rest = h.rect("Osgood, Cavernous").y;
    assert!(stretched > rest + 30.0, "{stretched} {rest}");
    h.event(Event::Down(Press::Primary));
}

#[test]
fn searching_filters_and_escape_restores() {
    let (mut h, mut d) = gallery(1240.0, 800.0);
    h.event(Event::Key(KeyPress { key: Key::Character("/".into()), ..KeyPress::typed('/') }));
    h.frame(&mut d);
    h.type_text(&mut d, "velvet");
    h.run(&mut d, 0.5);
    let cards =
        |h: &Harness| VOICES.iter().filter(|v| h.ui.find(&format!("{}, {}", v.name, v.manner)).is_some()).count();
    assert_eq!(cards(&h), 1);
    h.key(&mut d, NamedKey::Escape);
    h.run(&mut d, 0.5);
    assert!(cards(&h) > 10);
}

/// The lightest thing near a card's text decides whether it can be read.
#[test]
fn card_text_has_contrast_on_every_portrait() {
    let mut gpu = Gpu::headless().expect("a GPU");
    let art = VoiceArt::new(&mut gpu);
    let mut h = Harness::new(gpu, 160.0, 186.0, 1.0);
    for (i, v) in VOICES.iter().enumerate() {
        let l = look(&v.traits, i as u32, 0.0);
        h.scene.begin(160, 186, 1.0);
        let mut text = vc_ui::text::TextSystem::new(false);
        let mut p = Painter::new(&mut h.scene, &mut text);
        art.paint_card(&mut p, rect(0.0, 0.0, 160.0, 186.0), 0.0.into(), &l, i as u32, &Pose::default());
        let picture = h.gfx.capture(&mut h.scene, &mut text, 0.0).unwrap();
        let worst = |rows: std::ops::Range<u32>, ink: Color| {
            let mut low = f32::MAX;
            for y in rows {
                for x in 13..120 {
                    let [r, g, b, _] = picture.get_pixel(x, y).0;
                    let under = Color::hex((r as u32) << 16 | (g as u32) << 8 | b as u32);
                    low = low.min(under.lerp(ink.alpha(1.0), ink.a).contrast(under));
                }
            }
            low
        };
        let (name, manner) = (worst(138..157, WHITE), worst(160..174, WHITE.alpha(0.80)));
        assert!(name >= 4.5 && manner >= 4.5, "{}: {name:.1} {manner:.1}", v.name);
    }
}

#[test]
fn the_same_script_draws_the_same_picture() {
    let shot = || {
        let (mut h, mut d) = gallery(900.0, 600.0);
        d.select(30, &h.ui);
        h.run(&mut d, 0.2);
        h.capture().unwrap()
    };
    let (a, b) = (shot(), shot());
    let far = a.pixels().zip(b.pixels()).filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 2)).count();
    assert_eq!(far, 0);
}

/// One coin that is either in the left or in the right tray.
struct Trays {
    right: bool,
    glide: f32,
}

impl App for Trays {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        let coin = || El::row().size(40.0, 40.0).shared("coin", FLUID).access(Role::Image, "Coin");
        ui.with(El::row().key("left").at(0.0, 0.0).size(100.0, 100.0), |ui| {
            if !self.right {
                ui.add(coin());
            }
        });
        ui.with(El::row().key("right").at(300.0, 0.0).size(100.0, 100.0), |ui| {
            if self.right {
                ui.add(coin().size(80.0, 80.0));
            }
        });
        ui.add(El::row().key("flow").at(self.glide, 200.0).size(10.0, 10.0).flow(FLUID).access(Role::Image, "Flow"));
    }
}

#[test]
fn shared_elements_travel_and_layout_changes_glide() {
    let mut h = Harness::headless(500.0, 300.0, 1.0).unwrap();
    let mut t = Trays { right: false, glide: 0.0 };
    h.run(&mut t, 0.1);
    let from = h.rect("Coin");
    (t.right, t.glide) = (true, 200.0);
    h.run(&mut t, 0.08);
    let (mid, flow) = (h.rect("Coin"), h.rect("Flow").x);
    assert!(mid.x > from.x + 5.0 && mid.x < 290.0 && mid.w > 40.0 && mid.w < 80.0, "{mid:?}");
    assert!(flow > 2.0 && flow < 198.0, "{flow}");
    h.settle(&mut t, 600).expect("rests");
    assert_eq!((h.rect("Coin").x, h.rect("Coin").w, h.rect("Flow").x), (300.0, 80.0, 200.0));
}

#[test]
fn reduced_motion_arrives_at_once() {
    let mut h = Harness::headless(500.0, 300.0, 1.0).unwrap();
    h.ui.reduced_motion = true;
    let mut t = Trays { right: false, glide: 0.0 };
    h.run(&mut t, 0.1);
    (t.right, t.glide) = (true, 200.0);
    h.frame(&mut t);
    assert_eq!((h.rect("Coin").x, h.rect("Flow").x), (300.0, 200.0));
}

#[test]
fn a_long_list_only_describes_what_is_seen() {
    let (mut h, mut d) = gallery(1240.0, 800.0);
    d.page = 1;
    h.run(&mut d, 1.5);
    let rows = h.ui.names().iter().filter(|n| n.starts_with("Item ")).count();
    assert!(rows > 3 && rows < 12, "{rows}");
}

/// A page that scrolls, and in it a list that scrolls too. Both have rows of 40 pixels.
struct Nested {
    rows: usize,
    listed: usize,
}

impl App for Nested {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        ui.scroll_y(El::col().key("page").size(400.0, 600.0), |ui| {
            ui.scroll_y(El::col().key("list").w_full().h(200.0), |ui| {
                (0..self.listed).for_each(|i| {
                    _ = ui.add(El::row().key(i).w_full().h(40.0).access(Role::Label, format!("listed {i}")))
                });
            });
            (0..self.rows)
                .for_each(|i| _ = ui.add(El::row().key(i).w_full().h(40.0).access(Role::Label, format!("row {i}"))));
        });
    }
}

/// What moves a list: fingers whose movement goes on by itself, a wheel with notches, and a mouse that sends pixels and nothing else.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Device {
    Fingers,
    Notches,
    Pixels,
}

/// Moves by about 20 pixels in each of `n` frames.
fn scroll(h: &mut Harness, app: &mut impl App, device: Device, n: usize, down: bool) {
    let d = if down { 20.0 } else { -20.0 };
    let send = |h: &mut Harness, y: f32, phase| h.event(Event::Scroll(vec2(0.0, y), phase));
    if device == Device::Fingers {
        send(h, 0.0, ScrollPhase::Begin);
    }
    for i in 0..n {
        match device {
            Device::Notches => h.event(Event::Wheel(vec2(0.0, d / 64.0))),
            Device::Pixels => send(h, d, ScrollPhase::Move),
            // Half of it by the hand, the rest by itself.
            Device::Fingers => {
                if i == n / 2 {
                    send(h, 0.0, ScrollPhase::End);
                    send(h, 0.0, ScrollPhase::Begin);
                }
                send(h, d, ScrollPhase::Move)
            }
        };
        h.frame(app);
    }
    if device == Device::Fingers {
        send(h, 0.0, ScrollPhase::End);
    }
}

#[test]
fn every_device_comes_back_from_both_ends() {
    for device in [Device::Fingers, Device::Notches, Device::Pixels] {
        for (at, name, rows) in [(400.0, "row", 40), (100.0, "listed", 12)] {
            let mut app = Nested { rows: 40, listed: 12 };
            let mut h = Harness::headless(400.0, 600.0, 1.0).expect("a GPU");
            h.run(&mut app, 0.1);
            h.move_to(200.0, at);
            let first = format!("{name} 0");
            let top = h.rect(&first).y;
            for round in 0..3 {
                scroll(&mut h, &mut app, device, 120, true);
                let low = h.rect(&first).y;
                scroll(&mut h, &mut app, device, 14, false);
                h.run(&mut app, 0.6);
                let back = h.rect(&first).y - low;
                assert!(back > 100.0, "{device:?}, {name}, round {round}: {back} from the end");
                scroll(&mut h, &mut app, device, 120, false);
                scroll(&mut h, &mut app, device, 14, true);
                h.run(&mut app, 0.6);
                let away = top - h.rect(&first).y;
                assert!(away > 100.0, "{device:?}, {name}, round {round}: {away} from the top");
                scroll(&mut h, &mut app, device, 60, false);
                h.run(&mut app, 0.6);
                assert_eq!(h.rect(&first).y, top);
            }
            // What is in it grows and shrinks while it lies at its end.
            scroll(&mut h, &mut app, device, 120, true);
            h.run(&mut app, 0.6);
            let end = |h: &Harness, app: &Nested| {
                h.rect(&format!("{name} {}", if name == "row" { app.rows } else { app.listed } - 1)).bottom()
            };
            let bottom = end(&h, &app);
            (app.rows, app.listed) = if name == "row" { (rows * 2, 12) } else { (40, rows * 2) };
            h.frame(&mut app);
            scroll(&mut h, &mut app, device, 200, true);
            h.run(&mut app, 0.6);
            assert!((end(&h, &app) - bottom).abs() < 1.0, "{device:?}, {name}: the new end is reached");
            (app.rows, app.listed) = (40, 12);
            scroll(&mut h, &mut app, device, 10, true);
            h.run(&mut app, 1.5);
            assert!((end(&h, &app) - bottom).abs() < 1.0, "{device:?}, {name}: {} instead of {bottom}", end(&h, &app));
            let low = h.rect(&first).y;
            scroll(&mut h, &mut app, device, 14, false);
            h.run(&mut app, 0.6);
            assert!(h.rect(&first).y - low > 100.0, "{device:?}, {name}: after it became shorter");
        }
    }
}

/// The end of a movement reaches the list it began on, wherever the pointer is by then: a mouse with a touch surface moves on
/// while it scrolls. Otherwise the list would stay where it was pulled to.
#[test]
fn a_list_is_let_go_wherever_the_pointer_is() {
    for (wait, last) in [(0.05, ScrollPhase::End), (0.6, ScrollPhase::End), (0.6, ScrollPhase::Move)] {
        for to in [Some(vec2(200.0, 500.0)), None] {
            // Without a pointer nothing can go on.
            if (to, last) == (None, ScrollPhase::Move) {
                continue;
            }
            let mut app = Nested { rows: 40, listed: 12 };
            let mut h = Harness::headless(400.0, 600.0, 1.0).expect("a GPU");
            h.run(&mut app, 0.1);
            let top = h.rect("listed 0").y;
            h.move_to(200.0, 100.0);
            h.event(Event::Scroll(vec2(0.0, 0.0), ScrollPhase::Begin));
            for _ in 0..10 {
                h.event(Event::Scroll(vec2(0.0, -20.0), ScrollPhase::Move));
                h.frame(&mut app);
            }
            assert!(h.rect("listed 0").y > top + 30.0);
            h.event(to.map_or(Event::Leave, Event::Move));
            h.run(&mut app, wait);
            h.event(Event::Scroll(vec2(0.0, 0.0), last));
            h.run(&mut app, 1.0);
            assert_eq!(h.rect("listed 0").y, top, "{last:?} after {wait} s, pointer at {to:?}");
        }
    }
}
