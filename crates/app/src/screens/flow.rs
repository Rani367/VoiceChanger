//! Forms that live on a screen of their own and flow into each other where they meet: your voice
//! turning into six in the welcome, and voices becoming one on the blending table.

use vc_ui::{
    color::Lch,
    motion::SpringN,
    prelude::*,
    voice::{Blob, LOOK, Look, Pose, VoiceArt},
};

/// Kneading one form into another.
const MORPH: Motion = Motion::new(0.55, 1.0).eps(0.0008);
/// Travelling: a little overshoot, because they are soft.
pub const DRIFT: Motion = Motion::new(0.72, 0.74).px();
/// A form comes to rest this long after it was last disturbed, seconds.
const RESTLESS: f64 = 1.6;

/// One form with its own springs. Wherever it is sent, it keeps its speed.
#[derive(Clone, Debug)]
pub struct Form {
    /// Centre and radius in the window.
    pub at: SpringN<3>,
    look: SpringN<LOOK>,
    there: SpringN<1>,
    pose: Pose,
    energy: SpringN<1>,
    awake: f64,
    frame: u64,
}

impl Form {
    pub fn new(look: &Look, center: Vec2, radius: f32) -> Self {
        // No two of them breathe in step.
        let pose = Pose { slow: look.seed * 3.0, wave: look.seed * 7.0, presence: 1.0, ..Default::default() };
        Self {
            at: SpringN::at([center.x, center.y, radius], DRIFT), look: SpringN::at(look.pack(), MORPH), there: SpringN::at([1.0], SMOOTH), pose,
            energy: SpringN::at([0.0], Motion::new(1.2, 1.0)), awake: f64::MIN, frame: 0,
        }
    }
    /// It fades in, rather than being there.
    pub fn arriving(mut self) -> Self {
        (self.there.x, self.there.to) = ([0.0], [1.0]);
        self
    }

    pub fn center(&self) -> Vec2 {
        vec2(self.at.x[0], self.at.x[1])
    }
    pub fn radius(&self) -> f32 {
        self.at.x[2]
    }
    pub fn look(&self) -> Look {
        Look::unpack(&self.look.x)
    }

    /// Where it belongs from now on.
    pub fn go(&mut self, center: Vec2, radius: f32) {
        self.at.to = [center.x, center.y, radius]
    }
    pub fn become_(&mut self, look: &Look) {
        self.look.to = look.pack()
    }
    pub fn show(&mut self, on: bool) {
        self.there.to = [on as u8 as f32]
    }
    /// Whether it has faded away.
    pub fn is_gone(&self) -> bool {
        self.there.to == [0.0] && self.there.x[0] < 0.01
    }
    /// Its folds roll on for a moment.
    pub fn stir(&mut self, now: f64) {
        self.awake = now
    }
    /// Follows a finger exactly, or goes on with a movement of its own.
    pub fn hold(&mut self, held: bool) {
        self.at.motion = if held { Motion::new(0.10, 0.9).px() } else { DRIFT }
    }

    /// Moves on by one frame, however often the frame is described. `level` is how loud it is.
    pub fn step(&mut self, ui: &mut Ui, level: f32) {
        let restless = ui.time - self.awake < RESTLESS;
        if restless {
            ui.animate()
        }
        if self.frame == ui.frame_number() {
            return;
        }
        self.frame = ui.frame_number();
        if ui.reduced_motion {
            self.at.snap(self.at.to)
        }
        let speed = if level > self.pose.level { 30.0 } else { 9.0 };
        self.pose.level += (level - self.pose.level) * (1.0 - (-ui.dt * speed).exp());
        if self.pose.level < 0.004 && level < 0.004 {
            self.pose.level = 0.0
        }
        self.energy.to = [restless as u8 as f32];
        let moving = self.at.step(ui.dt) | self.look.step(ui.dt) | self.there.step(ui.dt) | self.energy.step(ui.dt);
        self.pose.advance(ui.dt, self.energy.x[0]);
        if moving || self.pose.level > 0.0 {
            ui.animate()
        }
    }

    pub fn blob(&self) -> Blob {
        let pose = Pose { presence: self.there.x[0].clamp(0.0, 1.0), ..self.pose };
        Blob { look: self.look(), pose, center: self.center(), radius: self.radius().max(0.0) }
    }
    pub fn level(&self) -> f32 {
        self.pose.level
    }
}

/// Paints them into the whole window. `pull` is how close they have to come to reach for each other.
pub fn paint(ui: &mut Ui, key: &'static str, art: VoiceArt, blobs: Vec<Blob>, pull: f32) {
    ui.add(El::row().key(key).cover().paint(move |p, _| art.paint_flow(p, &blobs, pull)));
}

/// The same body without any colour: you, before you are anyone else.
pub fn pearl(l: Look) -> Look {
    let grey = |c: Lch, light: f32| Lch(light, 0.0, c.2);
    Look { body: grey(l.body, 0.68), light: grey(l.light, 0.97), deep: grey(l.deep, 0.38), room: grey(l.room, 0.185), accent: grey(l.accent, 0.96), gloss: 0.85, ..l }
}

/// The colours of the window for a form. Without colour in the form there is none in the words either.
pub fn theme(l: &Look) -> Theme {
    let (t, k) = (l.theme(), (l.accent.1 / 0.10).clamp(0.0, 1.0));
    let grey = |light: f32, c: Color| Color::lch(light, 0.0, 0.0).alpha(c.a).lerp(c, k);
    Theme { text: grey(0.975, t.text), soft: grey(0.975, t.soft), faint: grey(0.975, t.faint), on_accent: grey(0.20, t.on_accent), ..t }
}

/// Not awake yet: its colour can only be guessed.
pub fn asleep(l: Look) -> Look {
    let dim = |c: Lch, k: f32| Lch(c.0 * k, c.1 * 0.30, c.2);
    Look { body: dim(l.body, 0.66), light: dim(l.light, 0.62), deep: dim(l.deep, 0.8), gloss: l.gloss * 0.35, ..l }
}
