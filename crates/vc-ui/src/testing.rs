//! Runs an interface without a window: a clock that only moves when told, scripted input, and
//! pictures. Works with the display locked, and gives the same result every time.
use crate::{
    app::App,
    geom::{Rect, Vec2, vec2},
    input::{Button, Event, KeyPress, NamedKey},
    render::{Gpu, GpuError, Renderer},
    scene::Scene,
    text::TextSystem,
    ui::{Ui, Wants},
};

pub struct Harness {
    pub ui: Ui,
    pub gfx: Renderer,
    pub scene: Scene,
    pub time: f64,
    /// Seconds per frame.
    pub step: f64,
    pub last: Option<Wants>,
}

impl Harness {
    /// A window of `w` by `h` logical pixels.
    pub fn new(gpu: Gpu, w: f32, h: f32, scale: f32) -> Self {
        let mut ui = Ui::new(TextSystem::new(false));
        ui.size = vec2(w, h);
        ui.scale = scale;
        ui.set_access(true);
        // Stand-in for the window's own buttons, so that layouts match the real thing.
        ui.chrome = crate::ui::Chrome { leading: 92.0, height: 52.0, ..Default::default() };
        Self { ui, gfx: Renderer::new(gpu), scene: Scene::default(), time: 0.0, step: 1.0 / 120.0, last: None }
    }
    pub fn headless(w: f32, h: f32, scale: f32) -> Result<Self, GpuError> {
        Ok(Self::new(Gpu::headless()?, w, h, scale))
    }

    /// One frame.
    pub fn frame(&mut self, app: &mut impl App) -> Wants {
        self.time += self.step;
        self.ui.period = self.step as f32;
        let (scene, gfx) = (&mut self.scene, &mut self.gfx);
        let wants = self.ui.run(self.time, scene, &mut |ui| app.ui(ui, gfx));
        self.last = Some(wants);
        wants
    }
    /// As many frames as fit in `seconds`.
    pub fn run(&mut self, app: &mut impl App, seconds: f64) {
        for _ in 0..(seconds / self.step).round() as usize {
            self.frame(app);
        }
    }
    /// Frames until nothing moves. Returns how many it took, or None if it never rests.
    pub fn settle(&mut self, app: &mut impl App, limit: usize) -> Option<usize> {
        (0..limit).find(|_| !self.frame(app).frame)
    }

    pub fn event(&mut self, e: Event) -> bool {
        self.ui.tick(self.time);
        self.ui.event(e)
    }
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.event(Event::Move(vec2(x, y)));
    }
    pub fn click_at(&mut self, app: &mut impl App, p: Vec2) {
        self.event(Event::Move(p));
        self.event(Event::Down(Button::Primary));
        self.frame(app);
        self.event(Event::Up(Button::Primary));
        self.frame(app);
    }
    /// Clicks the element with this accessible name.
    pub fn click(&mut self, app: &mut impl App, label: &str) {
        let r = self.rect(label);
        self.click_at(app, r.center());
    }
    /// Presses at `from`, moves in a few steps to `to`, and lets go.
    pub fn drag(&mut self, app: &mut impl App, from: Vec2, to: Vec2) {
        self.event(Event::Move(from));
        self.event(Event::Down(Button::Primary));
        self.frame(app);
        for i in 1..=8 {
            self.event(Event::Move(from.lerp(to, i as f32 / 8.0)));
            self.frame(app);
        }
        self.event(Event::Up(Button::Primary));
        self.frame(app);
    }
    pub fn key(&mut self, app: &mut impl App, key: NamedKey) {
        self.event(Event::Key(KeyPress::named(key)));
        self.frame(app);
    }
    pub fn type_text(&mut self, app: &mut impl App, text: &str) {
        for c in text.chars() {
            let k = if c == ' ' { KeyPress::named(NamedKey::Space) } else { KeyPress::typed(c) };
            self.event(Event::Key(k));
        }
        self.frame(app);
    }
    /// Where the element with this accessible name is.
    ///
    /// # Panics
    /// If there is none; the message lists what there is.
    pub fn rect(&self, label: &str) -> Rect {
        self.ui.find(label).unwrap_or_else(|| panic!("no {label:?} among {:?}", self.ui.names()))
    }

    /// The picture as of the last frame.
    pub fn capture(&mut self) -> Result<image::RgbaImage, GpuError> {
        self.gfx.capture(&mut self.scene, self.ui.text_system(), self.time as f32)
    }
}
