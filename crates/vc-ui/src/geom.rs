//! Points, rectangles and affine transforms, all in logical pixels unless a name says otherwise.
use std::ops::{Add, AddAssign, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl Vec2 {
    pub const ZERO: Vec2 = vec2(0.0, 0.0);
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
    pub fn lerp(self, to: Vec2, t: f32) -> Vec2 {
        self + (to - self) * t
    }
}
impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        vec2(self.x + o.x, self.y + o.y)
    }
}
impl AddAssign for Vec2 {
    fn add_assign(&mut self, o: Vec2) {
        *self = *self + o
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        vec2(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        vec2(self.x * k, self.y * k)
    }
}
impl Neg for Vec2 {
    type Output = Vec2;
    fn neg(self) -> Vec2 {
        vec2(-self.x, -self.y)
    }
}

/// An axis-aligned rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn from_corners(a: Vec2, b: Vec2) -> Rect {
        rect(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs())
    }
    pub fn origin(self) -> Vec2 {
        vec2(self.x, self.y)
    }
    pub fn center(self) -> Vec2 {
        vec2(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn at(self, x: f32, y: f32) -> Rect {
        rect(x, y, self.w, self.h)
    }
    pub fn offset(self, by: Vec2) -> Rect {
        rect(self.x + by.x, self.y + by.y, self.w, self.h)
    }
    /// Shrinks every side; a negative amount grows.
    pub fn inset(self, by: f32) -> Rect {
        rect(self.x + by, self.y + by, (self.w - 2.0 * by).max(0.0), (self.h - 2.0 * by).max(0.0))
    }
    pub fn contains(self, p: Vec2) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.right() && p.y < self.bottom()
    }
    pub fn intersect(self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        rect(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    pub fn union(self, o: Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        rect(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    pub fn lerp(self, o: Rect, t: f32) -> Rect {
        let f = |a: f32, b: f32| a + (b - a) * t;
        rect(f(self.x, o.x), f(self.y, o.y), f(self.w, o.w), f(self.h, o.h))
    }
}

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f32; 6]);

impl Default for Affine {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    pub fn translate(v: Vec2) -> Affine {
        Affine([1.0, 0.0, 0.0, 1.0, v.x, v.y])
    }
    pub fn scale(x: f32, y: f32) -> Affine {
        Affine([x, 0.0, 0.0, y, 0.0, 0.0])
    }
    pub fn rotate(angle: f32) -> Affine {
        let (s, c) = angle.sin_cos();
        Affine([c, s, -s, c, 0.0, 0.0])
    }
    /// Runs `self` with `p` as the fixed point.
    pub fn around(self, p: Vec2) -> Affine {
        Affine::translate(p) * self * Affine::translate(-p)
    }
    /// The transform that carries one rectangle onto another.
    pub fn map(from: Rect, to: Rect) -> Affine {
        let (sx, sy) = (to.w / from.w.max(1e-3), to.h / from.h.max(1e-3));
        Affine([sx, 0.0, 0.0, sy, to.x - from.x * sx, to.y - from.y * sy])
    }
    pub fn apply(self, p: Vec2) -> Vec2 {
        let m = self.0;
        vec2(m[0] * p.x + m[2] * p.y + m[4], m[1] * p.x + m[3] * p.y + m[5])
    }
    pub fn inverse(self) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        let k = if det.abs() < 1e-9 { 0.0 } else { 1.0 / det };
        Affine([d * k, -b * k, -c * k, a * k, (c * f - d * e) * k, (b * e - a * f) * k])
    }
    /// The bounding box of the transformed rectangle.
    pub fn bounds(self, r: Rect) -> Rect {
        let p = [r.origin(), vec2(r.right(), r.y), vec2(r.x, r.bottom()), vec2(r.right(), r.bottom())];
        let p = p.map(|p| self.apply(p));
        let min = p.iter().fold(vec2(f32::MAX, f32::MAX), |a, b| vec2(a.x.min(b.x), a.y.min(b.y)));
        let max = p.iter().fold(vec2(f32::MIN, f32::MIN), |a, b| vec2(a.x.max(b.x), a.y.max(b.y)));
        Rect::from_corners(min, max)
    }
    /// Mean linear scale.
    pub fn mean_scale(self) -> f32 {
        let m = self.0;
        (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
    }
    /// True when axes stay axis-aligned and unflipped, so text may snap to pixels.
    pub fn is_upright(self) -> bool {
        self.0[1].abs() < 1e-6 && self.0[2].abs() < 1e-6 && self.0[0] > 0.0 && self.0[3] > 0.0
    }
}

impl Mul for Affine {
    type Output = Affine;
    /// Applies `o` first, then `self`.
    fn mul(self, o: Affine) -> Affine {
        let (m, n) = (self.0, o.0);
        Affine([
            m[0] * n[0] + m[2] * n[1],
            m[1] * n[0] + m[3] * n[1],
            m[0] * n[2] + m[2] * n[3],
            m[1] * n[2] + m[3] * n[3],
            m[0] * n[4] + m[2] * n[5] + m[4],
            m[1] * n[4] + m[3] * n[5] + m[5],
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes_a_mixed_transform() {
        let m = Affine::translate(vec2(5.0, -3.0)) * Affine::rotate(0.7) * Affine::scale(2.0, 0.5);
        let p = m.inverse().apply(m.apply(vec2(3.0, 4.0)));
        assert!((p - vec2(3.0, 4.0)).length() < 1e-4);
    }

    #[test]
    fn map_carries_corners() {
        let (a, b) = (rect(10.0, 20.0, 100.0, 50.0), rect(-5.0, 0.0, 50.0, 200.0));
        let m = Affine::map(a, b);
        assert!((m.apply(a.origin()) - b.origin()).length() < 1e-4);
        assert!((m.apply(vec2(a.right(), a.bottom())) - vec2(b.right(), b.bottom())).length() < 1e-3);
    }
}
