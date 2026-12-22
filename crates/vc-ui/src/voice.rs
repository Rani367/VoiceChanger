//! Turns a voice's measured pitch, breath, grit and brightness into colour and form, and draws it:
//! as the large body on the stage, as the light of the room, and as card portraits.
use crate::{
    color::{Lch, hue_of_pitch, pitch_of_hz},
    geom::{Rect, Vec2, rect, vec2},
    render::{Draws, Gpu, Renderer},
    scene::{ImageId, PARAMS, Painter, Params, Radii, ShaderId},
};

const FORM: &str = include_str!("voice.wgsl");
/// Several bodies in one picture. In it `u[` of [`FORM`] is about the body at hand.
const FLOW: &str = include_str!("flow.wgsl");
/// Vectors that describe one body.
const EACH: usize = 12;
/// Bodies that can flow into each other.
pub const FLOWING: usize = PARAMS / EACH;
const BODY: &str = "fn shade(s: Shade) -> vec4f { return shade_body(s.px); }";
const ROOM: &str = "fn shade(s: Shade) -> vec4f {
    return vec4f(encode(shoulder(shade_room(s.px, s.size))) + dither(s.px) / 255.0 * 1.6, 1.0);
}";
// The same creature seen close up on its own ground. The foot is settled so that a name reads.
const CARD: &str = "fn shade(s: Shade) -> vec4f {
    let r = length((s.px - u[0].xy) / u[0].z);
    var ground = mix(u[6].rgb * 1.9 + u[5].rgb * 0.32, u[5].rgb * 0.75, smoothstep(1.1, 0.0, s.uv.y));
    ground += mix(u[3].rgb, u[4].rgb, 0.2) * exp(-max(r - 0.9, 0.0) * 2.6) * 0.32;
    let o = shade_body(s.px);
    var c = o.rgb + encode(shoulder(ground)) * (1.0 - o.a);
    let foot = smoothstep(0.50, 0.86, s.uv.y);
    c = mix(c, encode(u[6].rgb * 0.70 + u[5].rgb * 0.16), foot * u[7].z);
    return vec4f(c + dither(s.px) / 255.0, 1.0);
}";

/// The WGSL of the voice shaders, for checks on other systems.
pub fn sources() -> [(&'static str, String); 4] {
    let each = FORM.replace("u[", "u[o + ");
    let alone = |s| format!("{FORM}{s}");
    [("body", alone(BODY)), ("room", alone(ROOM)), ("card", alone(CARD)), ("flow", format!("var<private> o: u32;\n{each}{FLOW}"))]
}

/// What is measured from a voice's reference recording. All but the pitch run from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Traits {
    pub hz: f32,
    pub breath: f32,
    pub grit: f32,
    pub bright: f32,
}

/// Everything the shaders need, as plain numbers that can all be sprung at once: easing them
/// sweeps the colour along the spectrum and kneads one form into the next.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub pitch: f32,
    pub breath: f32,
    pub grit: f32,
    pub gloss: f32,
    pub seed: f32,
    /// Hues are not wrapped.
    pub body: Lch,
    pub light: Lch,
    pub deep: Lch,
    pub room: Lch,
    /// Readable on the room.
    pub accent: Lch,
    /// Width, height, squareness, swell; fold frequency, height, crease, twist; lean, tilt, swell
    /// frequency, tooth; second and third fold source.
    pub form: [f32; 14],
}

pub const LOOK: usize = 34;

impl Look {
    pub fn pack(&self) -> [f32; LOOK] {
        let mut v = [0.0; LOOK];
        v[..5].copy_from_slice(&[self.pitch, self.breath, self.grit, self.gloss, self.seed]);
        for (i, c) in [self.body, self.light, self.deep, self.room, self.accent].into_iter().enumerate() {
            // Hue moves in degrees; scaled so that one "arrived" distance suits every number.
            v[5 + i * 3..8 + i * 3].copy_from_slice(&[c.0, c.1, c.2 / 60.0]);
        }
        v[20..].copy_from_slice(&self.form);
        v
    }
    pub fn unpack(v: &[f32; LOOK]) -> Look {
        let c = |i: usize| Lch(v[5 + i * 3], v[6 + i * 3], v[7 + i * 3] * 60.0);
        let mut form = [0.0; 14];
        form.copy_from_slice(&v[20..]);
        Look {
            pitch: v[0],
            breath: v[1],
            grit: v[2],
            gloss: v[3],
            seed: v[4],
            body: c(0),
            light: c(1),
            deep: c(2),
            room: c(3),
            accent: c(4),
            form,
        }
    }
    pub fn theme(&self) -> crate::theme::Theme {
        crate::theme::Theme::new(self.accent, self.room)
    }
}

pub fn rand01(seed: u32, k: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9) ^ k.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x & 0xFF_FFFF) as f32 / 0x100_0000 as f32
}

/// `seed` gives neighbours of the same pitch different builds. `semitones` shifts the pitch.
pub fn look(v: &Traits, seed: u32, semitones: f32) -> Look {
    let pitch = pitch_of_hz(v.hz * 2f32.powf(semitones / 12.0));
    let h = hue_of_pitch(pitch);
    let r = |k| rand01(seed + 1, k);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    // The companion hue moves towards yellow for low voices and towards pink for high ones, so
    // neighbours differ without breaking the spectrum.
    let swing = 26.0 + 30.0 * r(1);
    let light_h = h + if pitch < 0.62 { swing } else { swing * 1.25 };
    let deep_h = h - (22.0 + 26.0 * r(2));
    let b = v.bright;
    // Greens turn acid quickly and dark yellow is olive: calm the first, lift the second, and let
    // the room jump from amber to green without stopping in between.
    let near = |centre: f32, width: f32| (1.0 - ((h - centre) / width).powi(2)).max(0.0);
    let (green, lime) = (near(145.0, 60.0), near(108.0, 38.0));
    let c = 0.200 - 0.050 * green - 0.020 * lime;
    let step = ((h - 92.0) / 30.0).clamp(0.0, 1.0);
    let room_h = if h < 70.0 {
        h - 8.0
    } else if h < 150.0 {
        62.0 + 90.0 * step * step * (3.0 - 2.0 * step)
    } else {
        h + 2.0
    };
    // Build. Low voices are broad and heavy with a few deep rolls; high ones are lighter with fine
    // pleats. Grit makes them craggy, brightness creases the folds, breath smooths them away.
    let slim = (r(4) - 0.5) * 2.0;
    let web = r(14);
    let form = [
        1.0 + 0.15 * slim,
        1.0 - 0.17 * slim,
        // Below 2 pinches towards a gem, above 2 fills out towards a cushion.
        mix(1.72, 2.55, r(3)),
        mix(0.12, 0.21, r(5)) * (1.0 + 0.30 * v.grit) * mix(1.1, 0.9, pitch),
        mix(10.0, 33.0, pitch) * mix(0.78, 1.30, r(6)),
        mix(0.062, 0.030, pitch) * mix(0.85, 1.30, r(7)) * (1.0 - 0.45 * v.breath),
        (0.10 + 0.75 * b * b) * (1.0 - 0.7 * v.breath) * mix(0.5, 1.0, r(8)),
        mix(0.8, 5.0, r(9) * r(9)),
        (r(10) - 0.5) * 1.6,
        (r(11) - 0.5) * 2.6,
        mix(1.0, 2.0, r(12)) + 0.5 * v.grit,
        0.022 * v.grit * v.grit,
        // Alone, one source makes the even pleats of a shell; together they weave a fingerprint.
        if web < 0.45 { 0.15 } else { 0.9 * web },
        if web < 0.45 { 0.10 } else { 0.8 * r(15) },
    ];
    Look {
        pitch,
        breath: v.breath,
        grit: v.grit,
        gloss: (1.0 - 0.72 * v.breath - 0.35 * v.grit).clamp(0.0, 1.0) * mix(0.75, 1.0, b),
        seed: r(13) * std::f32::consts::TAU,
        body: Lch(0.585 + 0.07 * b + 0.09 * lime, c, h),
        light: Lch(0.83 + 0.07 * b, c * 0.80, light_h),
        deep: Lch(0.30 + 0.05 * b, c * 0.72, deep_h - 14.0 * lime),
        room: Lch(0.190, 0.044 - 0.010 * lime, room_h),
        accent: Lch(0.83, 0.130 - 0.02 * green, h + 4.0),
        form,
    }
}

/// How the body is moving right now.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pose {
    /// Loudness, 0 to about 1.2.
    pub level: f32,
    /// 0 at rest, 1 while changing the voice.
    pub live: f32,
    /// Phases of the slow swell and of the folds, in radians. Advance them to move.
    pub slow: f32,
    pub wave: f32,
    /// 0 hidden, 1 there.
    pub presence: f32,
}

impl Pose {
    /// Moves on by `dt`. `energy` is 1 when awake and 0 when it should come to rest.
    pub fn advance(&mut self, dt: f32, energy: f32) {
        self.slow += dt * (0.22 * energy + 0.22 * self.live + 0.9 * self.level);
        self.wave += dt * (0.9 * energy + 3.6 * self.live + 7.0 * self.level);
    }
}

/// The voice shaders.
#[derive(Clone, Copy, Debug)]
pub struct VoiceArt {
    pub body: ShaderId,
    pub room: ShaderId,
    pub card: ShaderId,
    pub flow: ShaderId,
}

/// One of several bodies in [`VoiceArt::paint_flow`].
#[derive(Clone, Copy, Debug)]
pub struct Blob {
    pub look: Look,
    pub pose: Pose,
    pub center: Vec2,
    pub radius: f32,
}

/// Where the body sits, in device pixels of the rectangle being shaded.
fn params(l: &Look, p: &Pose, center: Vec2, radius: f32, foot: f32) -> Params {
    let mut u: Params = [[0.0; 4]; PARAMS];
    u[0] = [center.x, center.y, radius, p.presence];
    u[1] = [p.level, l.pitch, l.grit, l.breath];
    u[2] = [p.slow, p.wave, p.live, l.seed];
    (u[3], u[4], u[5], u[6]) = (l.body.linear(), l.light.linear(), l.deep.linear(), l.room.linear());
    u[3][3] = l.gloss;
    u[7] = [0.0, 0.0, foot, 0.0];
    for (i, v) in l.form.iter().enumerate() {
        u[8 + i / 4][i % 4] = *v
    }
    u
}

impl VoiceArt {
    pub fn new(gpu: &mut Gpu) -> Self {
        let [body, room, card, flow] = sources()
            .map(|(name, s)| gpu.add_shader(name, &s, if name == "card" { Draws::Direct } else { Draws::Cached }));
        Self { body, room, card, flow }
    }

    /// The window's background, lit by a body at `center`.
    pub fn paint_room(&self, p: &mut Painter, r: Rect, l: &Look, pose: &Pose, center: Vec2, radius: f32) {
        // Nothing in it is smaller than a hand, so a few pixels go a long way.
        let s = p.cached_scale(0.5 / p.scale());
        let u = params(l, pose, (center - r.origin()) * s, radius * s, 0.0);
        p.shader_cached(self.room, r, Radii::default(), &u, s, true);
    }

    /// The body itself. It needs some room around its radius; nothing is drawn outside that.
    pub fn paint_body(&self, p: &mut Painter, l: &Look, pose: &Pose, center: Vec2, radius: f32) {
        if pose.presence <= 0.001 {
            return;
        }
        let reach = radius * 1.42;
        let r = rect(center.x - reach, center.y - reach, reach * 2.0, reach * 2.0);
        // On a dense display the body is soft enough to do with fewer pixels than there are.
        let s = p.cached_scale(if p.scale() > 1.3 { (1.4 / p.scale()).max(0.7) } else { 1.0 });
        let u = params(l, pose, vec2(reach, reach) * s, radius * s, 0.0);
        p.shader_cached(self.body, r, Radii::default(), &u, s, false);
    }

    /// Bodies that flow into each other where they come closer than about `pull` pixels. Those that stand alone
    /// are pictures of their own, so whatever holds still costs nothing. At most [`FLOWING`] of them.
    pub fn paint_flow(&self, p: &mut Painter, blobs: &[Blob], pull: f32) {
        let mut rest: Vec<Blob> = blobs.iter().filter(|b| b.pose.presence > 0.001 && b.radius > 0.5).take(FLOWING).copied().collect();
        while !rest.is_empty() {
            // Everything that touches the first one, directly or through others.
            let mut group = vec![rest.remove(0)];
            let mut i = 0;
            while i < group.len() {
                let a = group[i];
                let near = |b: &mut Blob| (a.center - b.center).length() < 1.25 * (a.radius + b.radius) + pull;
                group.extend(rest.extract_if(.., near));
                i += 1;
            }
            if let [b] = group[..] {
                self.paint_alone(p, &b)
            } else {
                self.paint_group(p, &group, pull)
            }
        }
    }

    /// Drawn at one of a few fixed sizes, so that its picture is kept while it only grows or travels.
    fn paint_alone(&self, p: &mut Painter, b: &Blob) {
        const STEP: f32 = 1.3;
        let full = STEP.powf((b.radius.log(STEP) - 0.02).ceil());
        let m = crate::geom::Affine::translate(b.center) * crate::geom::Affine::scale(b.radius / full, b.radius / full);
        p.with_transform(m, |p| self.paint_body(p, &b.look, &b.pose, Vec2::ZERO, full));
    }

    fn paint_group(&self, p: &mut Painter, group: &[Blob], pull: f32) {
        let around = |b: &Blob| rect(b.center.x - b.radius, b.center.y - b.radius, 2.0 * b.radius, 2.0 * b.radius).inset(-0.42 * b.radius - 0.25 * pull);
        let r = group[1..].iter().fold(around(&group[0]), |r, b| r.union(around(b)));
        let s = p.cached_scale(if p.scale() > 1.3 { (1.4 / p.scale()).max(0.7) } else { 1.0 });
        let mut u: Params = [[0.0; 4]; PARAMS];
        for (b, u) in group.iter().zip(u.as_chunks_mut::<EACH>().0) {
            u.copy_from_slice(&params(&b.look, &b.pose, (b.center - r.origin()) * s, b.radius * s, 0.0)[..EACH]);
        }
        let largest = group.iter().fold(0.0, |m: f32, b| m.max(b.radius));
        u[7] = [group.len() as f32, pull / largest, 0.0, largest * s];
        p.shader_cached(self.flow, r, Radii::default(), &u, s, false);
    }

    /// Where the body sits in a portrait of `w` by `h`, and how large it is.
    pub fn framing(seed: u32, w: f32, h: f32) -> (Vec2, f32) {
        let r = |k| rand01(seed + 11, k);
        (vec2(w * (0.50 + 0.36 * (r(2) - 0.5)), h * 0.39 + w * 0.14 * (r(3) - 0.5)), w * (0.42 + 0.15 * r(1)))
    }

    /// A portrait's framing and stillness, fixed per voice.
    fn portrait(l: &Look, seed: u32, w: f32, h: f32, pose: &Pose) -> Params {
        let r = |k| rand01(seed + 11, k);
        let (center, radius) = Self::framing(seed, w, h);
        let still = Pose {
            level: 0.18 + 0.25 * r(4) + pose.level * 0.6,
            live: 1.0,
            slow: r(5) * 20.0 + pose.slow,
            wave: r(6) * std::f32::consts::TAU + pose.wave,
            presence: 1.0,
        };
        params(l, &still, center, radius, 0.90)
    }

    /// Draws a portrait now. Cheap enough for the few cards that are moving.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_card(&self, p: &mut Painter, r: Rect, radii: Radii, l: &Look, seed: u32, pose: &Pose) {
        let s = p.matrix().mean_scale();
        p.shader(self.card, r, radii, &Self::portrait(l, seed, r.w * s, r.h * s, pose));
    }

    /// Renders a portrait once into an image of `w` by `h` device pixels.
    pub fn bake_card(&self, r: &mut Renderer, l: &Look, seed: u32, w: u32, h: u32) -> ImageId {
        let u = Self::portrait(l, seed, w as f32, h as f32, &Pose::default());
        r.bake(self.card, &u, w, h)
    }
}

impl VoiceArt {
    /// Renders a small square portrait for lists: the whole body on its ground, no darker foot.
    pub fn bake_chip(&self, r: &mut Renderer, l: &Look, seed: u32, size: u32) -> ImageId {
        let s = size as f32;
        let still =
            Pose { level: 0.25, live: 1.0, slow: rand01(seed + 11, 5) * 20.0, presence: 1.0, ..Default::default() };
        r.bake(self.card, &params(l, &still, vec2(s, s) * 0.5, s * 0.46, 0.0), size, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_loses_nothing() {
        let l = look(&Traits { hz: 142.0, breath: 0.3, grit: 0.4, bright: 0.7 }, 9, 2.0);
        let m = Look::unpack(&l.pack());
        assert!(l.pack().iter().zip(m.pack()).all(|(a, b)| (a - b).abs() < 1e-5));
    }
}
