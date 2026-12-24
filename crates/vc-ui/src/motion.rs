//! Motion: springs that keep their velocity when the target changes, gesture velocity, and scroll
//! physics. Everything is solved in closed form, so the result does not depend on the frame rate.
use std::f32::consts::TAU;

/// How a spring feels. `response` is its natural period in seconds; `damping` 1.0 never overshoots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub response: f32,
    pub damping: f32,
    /// Distance from the target that counts as arrived.
    pub eps: f32,
}

impl Motion {
    pub const fn new(response: f32, damping: f32) -> Self {
        Self { response, damping, eps: 0.001 }
    }
    /// For values measured in pixels rather than 0..1.
    pub const fn px(self) -> Self {
        Self { eps: 0.03, ..self }
    }
    pub const fn eps(self, eps: f32) -> Self {
        Self { eps, ..self }
    }
    /// Starts later than its neighbours: each step stretches the response a little, so a group
    /// moves like cloth instead of like a plate, and stays interruptible.
    pub fn stagger(self, index: usize) -> Self {
        Self { response: self.response * (1.0 + 0.045 * index.min(12) as f32), ..self }
    }
}

/// Presses and hovers.
pub const QUICK: Motion = Motion::new(0.20, 0.90);
/// Toggles, selections, small moves.
pub const SNAPPY: Motion = Motion::new(0.30, 0.80);
/// Panels and layout changes.
pub const FLUID: Motion = Motion::new(0.46, 0.86);
/// Colour and opacity.
pub const SMOOTH: Motion = Motion::new(0.45, 1.0);
/// A little show-off.
pub const BOUNCY: Motion = Motion::new(0.42, 0.62);

/// `N` numbers on the same kind of spring.
#[derive(Clone, Copy, Debug)]
pub struct SpringN<const N: usize> {
    pub x: [f32; N],
    pub v: [f32; N],
    pub to: [f32; N],
    pub motion: Motion,
}

pub type Spring = SpringN<1>;

impl<const N: usize> SpringN<N> {
    pub fn at(x: [f32; N], motion: Motion) -> Self {
        Self { x, v: [0.0; N], to: x, motion }
    }
    pub fn snap(&mut self, x: [f32; N]) {
        (self.x, self.to, self.v) = (x, x, [0.0; N])
    }
    pub fn settled(&self) -> bool {
        self.x == self.to && self.v == [0.0; N]
    }
    /// Advances by `dt` seconds; returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.settled() {
            return false;
        }
        let w = TAU / self.motion.response.max(1e-3);
        let z = self.motion.damping.max(0.05);
        let mut moving = false;
        for i in 0..N {
            let (y, v) = damped(self.x[i] - self.to[i], self.v[i], w, z, dt);
            (self.x[i], self.v[i]) = (self.to[i] + y, v);
            moving |= y.abs() > self.motion.eps || v.abs() > self.motion.eps * w;
        }
        if !moving {
            self.snap(self.to)
        }
        moving
    }
}

impl Spring {
    pub fn new(x: f32, motion: Motion) -> Self {
        Self::at([x], motion)
    }
    pub fn value(&self) -> f32 {
        self.x[0]
    }
}

/// One step of `y'' + 2 z w y' + w² y = 0`, solved exactly.
fn damped(y: f32, v: f32, w: f32, z: f32, t: f32) -> (f32, f32) {
    if (z - 1.0).abs() < 1e-3 {
        let b = v + w * y;
        let e = (-w * t).exp();
        ((y + b * t) * e, (b - w * (y + b * t)) * e)
    } else if z < 1.0 {
        let wd = w * (1.0 - z * z).sqrt();
        let (s, c) = (wd * t).sin_cos();
        let e = (-z * w * t).exp();
        let b = (v + z * w * y) / wd;
        let y1 = e * (y * c + b * s);
        (y1, e * wd * (b * c - y * s) - z * w * y1)
    } else {
        let q = w * (z * z - 1.0).sqrt();
        let (r1, r2) = (-z * w + q, -z * w - q);
        let c2 = (v - r1 * y) / (r2 - r1);
        let c1 = y - c2;
        let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
        (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
    }
}

/// Speed of a pointer over its last few samples, in units per second.
#[derive(Clone, Debug, Default)]
pub struct Velocity {
    samples: Vec<(f64, f32)>,
}

impl Velocity {
    const WINDOW: f64 = 0.09;
    pub fn push(&mut self, time: f64, x: f32) {
        self.samples.retain(|s| time - s.0 <= Self::WINDOW);
        self.samples.push((time, x));
    }
    pub fn clear(&mut self) {
        self.samples.clear()
    }
    pub fn get(&self, now: f64) -> f32 {
        let mut recent = self.samples.iter().filter(|s| now - s.0 <= Self::WINDOW);
        let (Some(a), Some(b)) = (recent.next(), recent.next_back()) else { return 0.0 };
        let dt = (b.0 - a.0) as f32;
        if dt < 0.004 { 0.0 } else { (b.1 - a.1) / dt }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPhase {
    /// Fingers touched down.
    Begin,
    Move,
    /// Fingers lifted, or the system's momentum ran out.
    End,
}

/// Scroll position with momentum, rubber-banding and glides. `raw` may leave `0..=max`; what is
/// drawn is [`Scroll::offset`], which resists more the further it goes.
#[derive(Clone, Debug, Default)]
pub struct Scroll {
    raw: f32,
    pub max: f32,
    pub view: f32,
    glide: Option<Spring>,
    fling: f32,
    velocity: Velocity,
    touching: bool,
    ended: f64,
    /// Fingers are up and the system is sending its own momentum.
    momentum: bool,
    ignore: bool,
    travelled: f32,
    /// When it last moved, for fading scroll bars.
    pub moved: f64,
}

impl Scroll {
    /// What to draw: `raw` inside the bounds, a softened overshoot outside.
    pub fn offset(&self) -> f32 {
        let bound = self.raw.clamp(0.0, self.max);
        let over = self.raw - bound;
        if over == 0.0 {
            return self.raw;
        }
        let d = self.view.max(100.0);
        bound + over.signum() * d * (1.0 - 1.0 / (over.abs() * 0.55 / d + 1.0))
    }
    /// Where it is heading.
    pub fn target(&self) -> f32 {
        self.glide.map_or(self.raw, |g| g.to[0])
    }
    pub fn velocity(&self) -> f32 {
        self.glide.map_or(self.fling, |g| g.v[0])
    }
    pub fn jump(&mut self, to: f32) {
        self.raw = to.clamp(0.0, self.max.max(0.0));
        (self.glide, self.fling) = (None, 0.0);
    }
    pub fn glide_to(&mut self, to: f32, motion: Motion) {
        let mut s = Spring::new(self.raw, motion.px());
        s.v[0] = self.velocity();
        s.to[0] = to.clamp(0.0, self.max.max(0.0));
        (self.glide, self.fling) = (Some(s), 0.0);
    }
    /// A notched wheel jumps, so glide between the notches. Turning faster adds up.
    pub fn wheel_lines(&mut self, lines: f32, now: f64) {
        let to = self.target().clamp(0.0, self.max) + lines * 64.0;
        self.glide_to(to, Motion::new(0.24, 1.0));
        self.moved = now;
    }
    /// Trackpad deltas, already in pixels. The system supplies momentum after the fingers lift.
    pub fn wheel_pixels(&mut self, delta: f32, phase: ScrollPhase, now: f64) {
        self.moved = now;
        match phase {
            ScrollPhase::Begin => {
                // The system starts its momentum right after the lift; a new touch takes longer.
                self.momentum = now - self.ended < 0.06;
                self.touching = !self.momentum;
                self.ignore = false;
                if self.touching {
                    (self.glide, self.fling, self.travelled) = (None, 0.0, 0.0);
                    self.velocity.clear();
                }
            }
            ScrollPhase::End => {
                // Only a touch is followed by momentum. When a new touch stops the momentum, its beginning comes just as soon.
                self.ended = if self.touching { now } else { f64::NEG_INFINITY };
                (self.touching, self.momentum) = (false, false);
                if self.out_of_bounds() {
                    self.bounce(0.0)
                }
                return;
            }
            // Many mice send pixels and never say that a movement begins or ends. They stop at the edge.
            ScrollPhase::Move if !self.touching && !self.momentum => {
                self.jump((self.raw + delta).clamp(0.0, self.max.max(0.0)));
                return;
            }
            ScrollPhase::Move => {}
        }
        if self.ignore || (self.glide.is_some() && self.momentum) {
            return;
        }
        self.glide = None;
        self.raw += delta;
        self.travelled += delta;
        self.velocity.push(now, self.travelled);
        if self.out_of_bounds() && !self.touching {
            // Momentum reached the edge: hand its speed to a spring and stop listening.
            self.ignore = true;
            let v = self.velocity.get(now).clamp(-3000.0, 3000.0);
            self.bounce(v);
        }
    }
    /// For touch screens and dragging, where nobody else supplies momentum.
    pub fn drag(&mut self, delta: f32, now: f64) {
        (self.glide, self.fling, self.touching, self.moved) = (None, 0.0, true, now);
        self.raw += delta;
        self.travelled += delta;
        self.velocity.push(now, self.travelled);
    }
    pub fn release(&mut self, now: f64) {
        self.touching = false;
        let v = self.velocity.get(now);
        self.velocity.clear();
        if self.out_of_bounds() { self.bounce(v) } else { self.fling = v }
    }
    fn out_of_bounds(&self) -> bool {
        self.raw < 0.0 || self.raw > self.max
    }
    fn bounce(&mut self, velocity: f32) {
        let mut s = Spring::new(self.raw, Motion::new(0.42, 1.0).px());
        s.v[0] = velocity;
        s.to[0] = self.raw.clamp(0.0, self.max);
        (self.glide, self.fling) = (Some(s), 0.0);
    }
    pub fn step(&mut self, dt: f32, now: f64) -> bool {
        if let Some(g) = &mut self.glide {
            // The content may have shrunk on the way.
            g.to[0] = g.to[0].clamp(0.0, self.max);
            let moving = g.step(dt);
            self.raw = g.x[0];
            if !moving {
                self.glide = None
            }
            self.moved = now;
            return moving;
        }
        if self.fling != 0.0 {
            const DRAG: f32 = 2.6;
            let k = (-DRAG * dt).exp();
            self.raw += self.fling * (1.0 - k) / DRAG;
            self.fling *= k;
            self.moved = now;
            if self.out_of_bounds() {
                self.bounce(self.fling)
            } else if self.fling.abs() < 4.0 {
                self.fling = 0.0
            }
            return true;
        }
        if self.out_of_bounds() && !self.touching {
            self.bounce(0.0);
            return true;
        }
        false
    }
}

/// Speech-shaped level for demos and tests: phrases with pauses, about four syllables a second.
pub fn pretend_speech(t: f32) -> f32 {
    let phrase = ((t * 0.55).sin() + 0.35 * (t * 0.23 + 1.0).sin() + 0.55).clamp(0.0, 1.0);
    let syllable = (0.5 + 0.5 * (t * 25.0 + 2.0 * (t * 3.1).sin()).sin()).powf(1.4);
    let stress = 0.65 + 0.35 * (t * 7.3 + 0.7).sin();
    (phrase * (0.18 + 0.82 * syllable) * stress).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mut s: Spring, dt: f32, time: f32) -> Spring {
        for _ in 0..(time / dt).round() as usize {
            s.step(dt);
        }
        s
    }

    #[test]
    fn a_spring_does_not_depend_on_the_frame_rate() {
        for z in [0.6, 1.0, 1.4] {
            let mut s = Spring::new(0.0, Motion::new(0.5, z));
            s.to = [1.0];
            let (a, b) = (run(s, 1.0 / 60.0, 0.2), run(s, 1.0 / 240.0, 0.2));
            assert!((a.value() - b.value()).abs() < 1e-3, "{z}: {} {}", a.value(), b.value());
        }
    }

    #[test]
    fn retargeting_keeps_velocity() {
        let mut s = Spring::new(0.0, SNAPPY);
        s.to = [1.0];
        s = run(s, 0.008, 0.06);
        let v = s.v[0];
        assert!(v > 1.0);
        s.to = [-1.0];
        s.step(1e-5);
        assert!((s.v[0] - v).abs() < 0.02 * v);
    }

    #[test]
    fn springs_come_to_a_full_stop() {
        for m in [QUICK, SNAPPY, FLUID, SMOOTH, BOUNCY] {
            let mut s = Spring::new(0.0, m);
            s.to = [1.0];
            let n = (0..2000).take_while(|_| s.step(1.0 / 120.0)).count();
            assert!(n < 300 && s.settled(), "{m:?} took {n} frames");
        }
    }

    #[test]
    fn scroll_rubber_bands_and_returns() {
        let mut s = Scroll { max: 1000.0, view: 500.0, ..Default::default() };
        s.wheel_pixels(0.0, ScrollPhase::Begin, 1.0);
        s.wheel_pixels(-200.0, ScrollPhase::Move, 1.01);
        assert!(s.offset() < 0.0 && s.offset() > -120.0);
        s.wheel_pixels(0.0, ScrollPhase::End, 1.02);
        let mut n = 0;
        while s.step(1.0 / 120.0, 1.03) {
            n += 1;
            assert!(n < 200);
        }
        assert_eq!(s.offset(), 0.0);
    }

    #[test]
    fn momentum_into_the_edge_bounces_once_and_ignores_the_rest() {
        let mut s = Scroll { max: 1000.0, view: 500.0, ..Default::default() };
        s.jump(980.0);
        s.wheel_pixels(0.0, ScrollPhase::Begin, 1.0);
        s.wheel_pixels(5.0, ScrollPhase::Move, 1.01);
        s.wheel_pixels(0.0, ScrollPhase::End, 1.02);
        s.wheel_pixels(0.0, ScrollPhase::Begin, 1.03);
        let mut t = 1.03;
        let mut peak: f32 = 0.0;
        for _ in 0..240 {
            t += 1.0 / 120.0;
            s.wheel_pixels(12.0, ScrollPhase::Move, t);
            s.step(1.0 / 120.0, t);
            peak = peak.max(s.offset());
        }
        assert!(peak > 1000.0 && peak < 1120.0, "{peak}");
        assert_eq!(s.offset(), 1000.0);
    }

    /// At either end it has to go back at once: with a mouse that never says that a movement begins, and with fingers that touch
    /// again while the list still bounces.
    #[test]
    fn it_always_comes_back_from_the_edge() {
        for (at, away) in [(0.0, -30.0), (1000.0, 30.0)] {
            let mut s = Scroll { max: 1000.0, view: 500.0, ..Default::default() };
            s.jump(at);
            let mut t = 5.0;
            let mut tick = |s: &mut Scroll, delta: f32, phase| {
                t += 1.0 / 120.0;
                s.wheel_pixels(delta, phase, t);
                s.step(1.0 / 120.0, t);
            };
            for _ in 0..60 {
                tick(&mut s, away, ScrollPhase::Move);
            }
            assert_eq!(s.offset(), at, "a mouse stops at the edge");
            for _ in 0..10 {
                tick(&mut s, -away, ScrollPhase::Move);
            }
            assert_eq!((s.offset() - at).abs(), 300.0);

            // Fingers: a swipe into the edge, its momentum, and before that ends the next swipe, the other way.
            s.jump(at);
            tick(&mut s, 0.0, ScrollPhase::Begin);
            tick(&mut s, away, ScrollPhase::Move);
            tick(&mut s, 0.0, ScrollPhase::End);
            tick(&mut s, 0.0, ScrollPhase::Begin);
            for _ in 0..12 {
                tick(&mut s, away, ScrollPhase::Move);
            }
            assert!((s.offset() - at) * away > 0.0, "it bounces");
            tick(&mut s, 0.0, ScrollPhase::End);
            tick(&mut s, 0.0, ScrollPhase::Begin);
            for _ in 0..10 {
                tick(&mut s, -away, ScrollPhase::Move);
            }
            assert!((s.offset() - at) * away < -150.0, "{} from the edge", s.offset() - at);
        }
    }

    #[test]
    fn wheel_notches_add_up() {
        let mut s = Scroll { max: 1000.0, view: 500.0, ..Default::default() };
        s.wheel_lines(1.0, 0.0);
        s.wheel_lines(1.0, 0.01);
        assert_eq!(s.target(), 128.0);
    }
}
