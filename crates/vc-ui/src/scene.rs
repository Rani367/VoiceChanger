//! The display list. A [`Painter`] turns shapes, text, images and shader fills into a flat list of
//! instances with a transform, a clip chain and an opacity each; the renderer draws it in order.
use crate::{
    color::{CLEAR, Color},
    geom::{Affine, Rect, Vec2, rect, vec2},
    icon::Icon,
    text::{TextLayout, TextStyle, TextSystem},
};
use bytemuck::{Pod, Zeroable};

/// A picture on the GPU, made by [`crate::render::Gpu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageId(pub(crate) u32);
/// A custom fragment shader, registered with [`crate::render::Gpu::add_shader`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShaderId(pub(crate) u32);

/// Vectors for a custom shader to interpret: enough for eight voices that flow into each other.
pub const PARAMS: usize = 96;
pub type Params = [[f32; 4]; PARAMS];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fill {
    Solid(Color),
    /// From and to are fractions of the rectangle. Mixed in OKLab.
    Linear(Vec2, Vec2, Color, Color),
    /// Centre as a fraction of the rectangle, radius in pixels.
    Radial(Vec2, f32, Color, Color),
}

impl From<Color> for Fill {
    fn from(c: Color) -> Self {
        Fill::Solid(c)
    }
}

impl Fill {
    pub fn vertical(top: Color, bottom: Color) -> Fill {
        Fill::Linear(vec2(0.0, 0.0), vec2(0.0, 1.0), top, bottom)
    }
}

/// Corner radii: top left, top right, bottom right, bottom left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Radii(pub [f32; 4]);

impl From<f32> for Radii {
    fn from(r: f32) -> Self {
        Radii([r; 4])
    }
}
impl From<[f32; 4]> for Radii {
    fn from(r: [f32; 4]) -> Self {
        Radii(r)
    }
}

/// How far corners bend from a circle (0) towards a superellipse (1).
pub const SQUIRCLE: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub color: Color,
    /// Gaussian sigma in logical pixels.
    pub blur: f32,
    pub offset: Vec2,
    pub spread: f32,
}

impl Shadow {
    pub const fn new(color: Color, blur: f32, y: f32) -> Self {
        Self { color, blur, offset: vec2(0.0, y), spread: 0.0 }
    }
}

/// Frosted material: blurs, saturates and tints whatever is already painted below it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// Gaussian sigma in logical pixels.
    pub blur: f32,
    pub tint: Color,
    pub saturation: f32,
    /// How many pixels the rim bends the picture inwards.
    pub refraction: f32,
    /// Strength of the light caught by the rim, 0..1.
    pub rim: f32,
}

impl Default for Glass {
    fn default() -> Self {
        Self {
            blur: 22.0,
            tint: Color { r: 1.0, g: 1.0, b: 1.0, a: 0.05 },
            saturation: 1.35,
            refraction: 14.0,
            rim: 1.0,
        }
    }
}

pub(crate) mod kind {
    pub const QUAD: u32 = 0;
    pub const SHADOW: u32 = 1;
    pub const MASK: u32 = 2;
    pub const COLOR_GLYPH: u32 = 3;
    pub const IMAGE: u32 = 4;
    pub const GLASS: u32 = 5;
    pub const LAYER: u32 = 6;
    pub const SHADER: u32 = 7;
    pub const CACHED: u32 = 8;
}

/// Which fragment shader draws a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pipe {
    Quad,
    Shadow,
    Glyph,
    Picture,
    Glass,
}

impl Pipe {
    pub const ALL: [(Pipe, &str); 5] = [
        (Pipe::Quad, "fs_quad"),
        (Pipe::Shadow, "fs_shadow"),
        (Pipe::Glyph, "fs_glyph"),
        (Pipe::Picture, "fs_picture"),
        (Pipe::Glass, "fs_glass"),
    ];
    pub fn of(kind: u32) -> Pipe {
        match kind {
            kind::QUAD => Pipe::Quad,
            kind::SHADOW => Pipe::Shadow,
            kind::MASK | kind::COLOR_GLYPH => Pipe::Glyph,
            kind::GLASS => Pipe::Glass,
            _ => Pipe::Picture,
        }
    }
}

/// One drawn shape. The layout matches `Inst` in ui.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct Inst {
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    pub m: [f32; 4],
    /// Translation x, y; opacity; corner smoothing.
    pub t: [f32; 4],
    pub c0: [f32; 4],
    pub c1: [f32; 4],
    pub grad: [f32; 4],
    pub border0: [f32; 4],
    pub border1: [f32; 4],
    pub uv: [f32; 4],
    /// Border width, blur sigma, saturation or image zoom, refraction.
    pub misc: [f32; 4],
    /// Kind, clip, fill type, and whether `grad` holds the only part that needs drawing.
    pub ids: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct Clip {
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    /// Device to local.
    pub m: [f32; 4],
    /// Translation x, y; smoothing; parent clip.
    pub t: [f32; 4],
    /// Soft edge widths: top, right, bottom, left.
    pub fade: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
    Draw {
        start: u32,
        end: u32,
        image: Option<ImageId>,
        pipe: Pipe,
    },
    Shader {
        id: ShaderId,
        inst: u32,
        params: u32,
    },
    /// Run a shader into a picture of `size` unless the same one is still around, then draw `inst`
    /// with it. `fill` is the instance that covers that picture.
    Cached {
        id: ShaderId,
        fill: u32,
        inst: u32,
        params: u32,
        size: [u32; 2],
    },
    /// Blur `area` (device pixels) of the base picture by `sigma` device pixels, then draw `inst`.
    Glass {
        inst: u32,
        sigma: f32,
        area: Rect,
    },
    Begin {
        area: Rect,
    },
    End {
        inst: u32,
        sigma: f32,
        area: Rect,
    },
}

#[derive(Default)]
pub struct Scene {
    pub(crate) insts: Vec<Inst>,
    pub(crate) clips: Vec<Clip>,
    pub(crate) params: Vec<Params>,
    pub(crate) ops: Vec<Op>,
    pub(crate) size: [u32; 2],
    pub(crate) scale: f32,
    /// 1, or less when the GPU has too little time; see [`Painter::cached_scale`].
    pub(crate) detail: f32,
    /// Some text was drawn between pixels because it was moving; draw once more when it rests.
    pub(crate) unsnapped: bool,
}

impl Scene {
    pub fn begin(&mut self, width: u32, height: u32, scale: f32) {
        self.insts.clear();
        self.clips.clear();
        self.params.clear();
        self.ops.clear();
        self.clips.push(Clip {
            rect: [-1e6, -1e6, 2e6, 2e6],
            m: [1.0, 0.0, 0.0, 1.0],
            t: [0.0, 0.0, 0.0, -1.0],
            ..Default::default()
        });
        (self.size, self.scale, self.unsnapped) = ([width, height], scale, false);
        if self.detail == 0.0 {
            self.detail = 1.0
        }
    }
    fn push(&mut self, inst: Inst, image: Option<ImageId>) {
        let i = self.insts.len() as u32;
        let pipe = Pipe::of(inst.ids[0]);
        self.insts.push(inst);
        if let Some(Op::Draw { end, image: bound, pipe: last, .. }) = self.ops.last_mut()
            && *end == i
            && *last == pipe
            && (image.is_none() || bound.is_none() || *bound == image)
        {
            *end = i + 1;
            *bound = bound.or(image);
            return;
        }
        self.ops.push(Op::Draw { start: i, end: i + 1, image, pipe });
    }
    /// Numbers for a quick look at cost.
    pub fn stats(&self) -> (usize, usize) {
        (self.insts.len(), self.ops.len())
    }
}

/// A filled, bordered, rounded rectangle.
#[derive(Clone, Copy, Debug)]
pub struct Quad {
    pub rect: Rect,
    pub radii: Radii,
    pub smooth: f32,
    pub fill: Fill,
    pub border: f32,
    /// Border colour at the top and bottom edge.
    pub border_colors: [Color; 2],
}

impl Quad {
    pub fn new(rect: Rect, fill: impl Into<Fill>) -> Self {
        Self {
            rect,
            radii: Radii::default(),
            smooth: SQUIRCLE,
            fill: fill.into(),
            border: 0.0,
            border_colors: [CLEAR; 2],
        }
    }
    pub fn radius(self, r: impl Into<Radii>) -> Self {
        Self { radii: r.into(), ..self }
    }
    pub fn smooth(self, smooth: f32) -> Self {
        Self { smooth, ..self }
    }
    pub fn border(self, width: f32, color: Color) -> Self {
        Self { border: width, border_colors: [color; 2], ..self }
    }
    pub fn border_vertical(self, width: f32, top: Color, bottom: Color) -> Self {
        Self { border: width, border_colors: [top, bottom], ..self }
    }
}

/// Draws into a [`Scene`]. Coordinates are logical pixels in the current transform.
pub struct Painter<'a> {
    pub scene: &'a mut Scene,
    pub text: &'a mut TextSystem,
    m: Affine,
    clip: u32,
    opacity: f32,
    /// Off while the thing being drawn moves, so text glides instead of stepping pixel by pixel.
    pub snap: bool,
    /// Device rectangle that can still be seen, for skipping what cannot.
    visible: Rect,
}

impl<'a> Painter<'a> {
    pub fn new(scene: &'a mut Scene, text: &'a mut TextSystem) -> Self {
        let (s, [w, h]) = (scene.scale, scene.size);
        let visible = rect(0.0, 0.0, w as f32, h as f32);
        Self { scene, text, m: Affine::scale(s, s), clip: 0, opacity: 1.0, snap: true, visible }
    }

    /// Device pixels per logical pixel, without transforms.
    pub fn scale(&self) -> f32 {
        self.scene.scale
    }
    /// Local to device pixels.
    pub fn matrix(&self) -> Affine {
        self.m
    }
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn with_transform<R>(&mut self, m: Affine, f: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.m;
        self.m = old * m;
        let out = f(self);
        self.m = old;
        out
    }

    /// Multiplies the opacity of everything drawn inside. Overlapping things show through each
    /// other; use [`Painter::layer`] when that matters.
    pub fn with_opacity<R>(&mut self, k: f32, f: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.opacity;
        self.opacity = old * k.clamp(0.0, 1.0);
        let out = f(self);
        self.opacity = old;
        out
    }

    /// Clips to a rounded rectangle that moves with the current transform. `fade` softens the
    /// top, right, bottom and left edges over that many pixels.
    pub fn with_clip<R>(&mut self, r: Rect, radii: Radii, fade: [f32; 4], f: impl FnOnce(&mut Self) -> R) -> R {
        let inv = self.m.inverse().0;
        let clip = Clip {
            rect: [r.x, r.y, r.w, r.h],
            radii: radii.0,
            m: [inv[0], inv[1], inv[2], inv[3]],
            t: [inv[4], inv[5], SQUIRCLE, self.clip as f32],
            fade,
        };
        let id = self.scene.clips.len() as u32;
        self.scene.clips.push(clip);
        let old = (self.clip, self.visible);
        self.clip = id;
        self.visible = self.visible.intersect(self.m.bounds(r));
        let out = f(self);
        (self.clip, self.visible) = old;
        out
    }

    /// Draws `f` as one picture, then puts it down with an opacity and a blur. `bounds` must
    /// cover what is drawn.
    pub fn layer<R>(&mut self, bounds: Rect, opacity: f32, blur: f32, f: impl FnOnce(&mut Self) -> R) -> R {
        let sigma = blur * self.m.mean_scale();
        let [w, h] = self.scene.size;
        let area = self.m.bounds(bounds.inset(-3.0 * blur)).inset(-1.0).intersect(rect(0.0, 0.0, w as f32, h as f32));
        self.scene.ops.push(Op::Begin { area });
        let (old_opacity, old_clip) = (std::mem::replace(&mut self.opacity, 1.0), self.clip);
        self.clip = 0;
        let out = f(self);
        (self.opacity, self.clip) = (old_opacity, old_clip);
        let inst = Inst {
            rect: [area.x, area.y, area.w, area.h],
            m: [1.0, 0.0, 0.0, 1.0],
            t: [0.0, 0.0, self.opacity * opacity.clamp(0.0, 1.0), 0.0],
            ids: [kind::LAYER, self.clip, 0, 0],
            ..Default::default()
        };
        self.scene.insts.push(inst);
        self.scene.ops.push(Op::End { inst: self.scene.insts.len() as u32 - 1, sigma, area });
        out
    }

    /// The clips that can touch something whose device bounds are `b`: those it lies well inside
    /// of are left out, which spares every one of its pixels the question.
    fn clip_for(&self, b: Rect) -> u32 {
        let mut id = self.clip;
        while id != 0 {
            let c = &self.scene.clips[id as usize];
            let m = Affine([c.m[0], c.m[1], c.m[2], c.m[3], c.t[0], c.t[1]]);
            if !m.is_upright() {
                return id;
            }
            let l = m.bounds(b);
            let r = c.radii.iter().fold(0.0f32, |a, b| a.max(*b)) * 0.45;
            let [top, right, bottom, left] = c.fade.map(|f| f.max(r) + 1.0);
            let [x, y, w, h] = c.rect;
            if l.x < x + left || l.y < y + top || l.right() > x + w - right || l.bottom() > y + h - bottom {
                return id;
            }
            id = c.t[3] as u32;
        }
        0
    }

    fn base(&self, r: Rect, radii: Radii, smooth: f32, kind: u32) -> Inst {
        self.base_in(r, radii, smooth, kind, 1.0)
    }

    /// `reach` is how far outside `r` it draws.
    fn base_in(&self, r: Rect, radii: Radii, smooth: f32, kind: u32, reach: f32) -> Inst {
        let m = self.m.0;
        Inst {
            rect: [r.x, r.y, r.w, r.h],
            radii: radii.0,
            m: [m[0], m[1], m[2], m[3]],
            t: [m[4], m[5], self.opacity, smooth],
            ids: [kind, self.clip_for(self.m.bounds(r.inset(-reach))), 0, 0],
            ..Default::default()
        }
    }

    /// Whether any part of `r`, grown by `margin`, can be seen.
    pub fn sees(&self, r: Rect, margin: f32) -> bool {
        self.opacity > 0.001 && !self.m.bounds(r.inset(-margin)).intersect(self.visible).is_empty()
    }

    pub fn quad(&mut self, q: Quad) {
        if !self.sees(q.rect, 1.0) {
            return;
        }
        let mut i = self.base(q.rect, q.radii, q.smooth, kind::QUAD);
        set_fill(&mut i, q.fill, q.rect);
        i.border0 = q.border_colors[0].array();
        i.border1 = q.border_colors[1].array();
        i.misc[0] = q.border;
        if q.fill == Fill::Solid(CLEAR) {
            // Just an outline: leave the middle alone.
            let r = q.radii.0.iter().fold(0.0f32, |a, b| a.max(*b)) * 0.45;
            return self.frame(i, q.rect.inset(-1.0), q.rect.inset(q.border.max(1.0) + r + 1.0));
        }
        self.scene.push(i, None);
    }

    /// Draws `inst` only between two rectangles.
    fn frame(&mut self, inst: Inst, outer: Rect, hole: Rect) {
        if hole.w < 8.0 || hole.h < 8.0 {
            return self.scene.push(inst, None);
        }
        let bands = [
            rect(outer.x, outer.y, outer.w, hole.y - outer.y),
            rect(outer.x, hole.bottom(), outer.w, outer.bottom() - hole.bottom()),
            rect(outer.x, hole.y, hole.x - outer.x, hole.h),
            rect(hole.right(), hole.y, outer.right() - hole.right(), hole.h),
        ];
        for b in bands {
            if b.w > 0.0 && b.h > 0.0 && self.sees(b, 0.0) {
                let mut i = inst;
                (i.grad, i.ids[3]) = ([b.x, b.y, b.w, b.h], 1);
                i.ids[1] = self.clip_for(self.m.bounds(b));
                self.scene.push(i, None);
            }
        }
    }

    /// The shadow `caster` throws; it is left out where the caster itself is, as in CSS.
    pub fn shadow(&mut self, caster: Rect, radii: Radii, s: Shadow) {
        let r = caster.offset(s.offset).inset(-s.spread);
        if s.color.a <= 0.001 || !self.sees(r, s.blur * 3.0) {
            return;
        }
        let wide = Radii(radii.0.map(|x| if x > 0.0 { x + s.spread } else { 0.0 }));
        let mut i = self.base_in(r, wide, 0.0, kind::SHADOW, s.blur * 3.0);
        i.c0 = s.color.array();
        i.misc[1] = s.blur.max(0.1);
        i.uv = [caster.x, caster.y, caster.w, caster.h];
        (i.border0, i.t[3]) = (radii.0, SQUIRCLE);
        let deep = radii.0.iter().fold(0.0f32, |a, b| a.max(*b)) * 0.45 + 1.0;
        self.frame(i, r.inset(-3.0 * i.misc[1]), caster.inset(deep));
    }

    /// An image cropped to fill `r`; `zoom` above 1 moves closer.
    pub fn image(&mut self, id: ImageId, r: Rect, radii: Radii, zoom: f32, tint: Color) {
        if !self.sees(r, 1.0) {
            return;
        }
        let mut i = self.base(r, radii, SQUIRCLE, kind::IMAGE);
        i.c0 = tint.array();
        i.misc[2] = zoom;
        self.scene.push(i, Some(id));
    }

    /// Fills `r` with a custom shader.
    pub fn shader(&mut self, id: ShaderId, r: Rect, radii: Radii, params: &Params) {
        if !self.sees(r, 1.0) {
            return;
        }
        let i = self.base(r, radii, SQUIRCLE, kind::SHADER);
        self.scene.insts.push(i);
        self.scene.params.push(*params);
        let (inst, params) = (self.scene.insts.len() as u32 - 1, self.scene.params.len() as u32 - 1);
        self.scene.ops.push(Op::Shader { id, inst, params });
    }

    /// Pixels per logical pixel that [`Painter::shader_cached`] will use for `sharpness` (1 is
    /// every device pixel). Work out a cached shader's numbers with this.
    pub fn cached_scale(&self, sharpness: f32) -> f32 {
        self.scene.scale * sharpness * self.scene.detail.clamp(0.3, 1.0)
    }

    /// Like [`Painter::shader`], but drawn at `scale` pixels per logical pixel in high precision
    /// and kept: as long as the numbers stay the same it costs one image, however it is moved.
    /// For large soft things. The shader must not read the time. `soft` smooths the enlargement,
    /// for pictures without edges.
    pub fn shader_cached(&mut self, id: ShaderId, r: Rect, radii: Radii, params: &Params, scale: f32, soft: bool) {
        if !self.sees(r, 1.0) {
            return;
        }
        let size = [(r.w * scale).ceil().max(1.0), (r.h * scale).ceil().max(1.0)];
        let fill = Inst {
            rect: [0.0, 0.0, size[0] / scale, size[1] / scale],
            m: [scale, 0.0, 0.0, scale],
            t: [0.0, 0.0, 1.0, 0.0],
            ids: [kind::SHADER, 0, 0, 0],
            ..Default::default()
        };
        let mut i = self.base(r, radii, SQUIRCLE, kind::CACHED);
        // How much of the picture the rectangle covers, in its pixels.
        i.uv = [r.w * scale, r.h * scale, 0.0, 0.0];
        i.misc[0] = soft as u8 as f32;
        self.scene.insts.extend([fill, i]);
        self.scene.params.push(*params);
        let (inst, params) = (self.scene.insts.len() as u32 - 1, self.scene.params.len() as u32 - 1);
        let size = size.map(|v| v as u32);
        self.scene.ops.push(Op::Cached { id, fill: inst - 1, inst, params, size });
    }

    pub fn glass(&mut self, r: Rect, radii: Radii, g: Glass) {
        if !self.sees(r, 1.0) {
            return;
        }
        let k = self.m.mean_scale();
        let mut i = self.base(r, radii, SQUIRCLE, kind::GLASS);
        i.c0 = g.tint.array();
        i.misc = [g.rim, g.blur, g.saturation, g.refraction];
        self.scene.insts.push(i);
        let area = self.m.bounds(r).intersect(rect(0.0, 0.0, self.scene.size[0] as f32, self.scene.size[1] as f32));
        let inst = self.scene.insts.len() as u32 - 1;
        self.scene.ops.push(Op::Glass { inst, sigma: g.blur * k, area });
    }

    /// Lays out and draws in one go; returns the size.
    pub fn text(&mut self, text: &str, style: &TextStyle, at: Vec2, fill: impl Into<Fill>) -> Vec2 {
        let layout = self.text.layout(text, style, None);
        self.text_layout(&layout, at, fill);
        layout.size
    }

    /// Text centred in a rectangle.
    pub fn text_centered(&mut self, text: &str, style: &TextStyle, r: Rect, fill: impl Into<Fill>) {
        let layout = self.text.layout(text, style, None);
        let at = r.center() - layout.size * 0.5;
        self.text_layout(&layout, at, fill);
    }

    pub fn text_layout(&mut self, layout: &TextLayout, at: Vec2, fill: impl Into<Fill>) {
        let bounds = rect(at.x, at.y, layout.size.x, layout.size.y);
        if self.sees(bounds, 8.0) {
            self.glyph_runs(&layout.runs, at, fill.into(), bounds)
        }
    }

    pub(crate) fn glyph_runs(&mut self, runs: &[crate::text::Run], at: Vec2, fill: Fill, bounds: Rect) {
        let raster = self.raster_scale();
        let exact = self.m.is_upright() && (raster - self.m.0[0]).abs() < 1e-4 && (raster - self.m.0[3]).abs() < 1e-4;
        for run in runs {
            for &(id, p) in &run.glyphs {
                let local = at + p;
                let d = self.m.apply(local);
                let sub = if exact { ((d.x - d.x.floor()) * 4.0).floor() as u8 & 3 } else { 0 };
                let Some(g) = self.text.glyph(run, id, raster, sub) else { continue };
                let k = if g.color { kind::COLOR_GLYPH } else { kind::MASK };
                self.bitmap(g, local, d, raster, exact, k, fill, bounds, sub as f32 / 4.0);
            }
        }
    }

    /// `size` logical pixels wide, centred on `center`. `stroke` is in 24ths of the size.
    pub fn icon(&mut self, icon: Icon, center: Vec2, size: f32, stroke: f32, fill: impl Into<Fill>) {
        let bounds = rect(center.x - size * 0.5, center.y - size * 0.5, size, size);
        if !self.sees(bounds, 2.0) {
            return;
        }
        let raster = self.raster_scale();
        let exact = self.m.is_upright() && (raster - self.m.0[0]).abs() < 1e-4;
        let d = self.m.apply(bounds.origin());
        let d = if self.snap { vec2((d.x * 2.0).round() * 0.5, (d.y * 2.0).round() * 0.5) } else { d };
        let quarter = |v: f32| if exact { ((v - v.floor()) * 4.0).floor() as u8 & 3 } else { 0 };
        let sub = (quarter(d.x), quarter(d.y));
        let Some(g) = self.text.icon(icon, (size * raster).max(1.0), stroke, sub) else { return };
        if exact {
            let at = vec2(d.x - sub.0 as f32 / 4.0, d.y - sub.1 as f32 / 4.0) + g.offset;
            self.device_bitmap(g, at, kind::MASK, fill.into(), bounds);
        } else {
            self.bitmap(g, bounds.origin(), d, raster, false, kind::MASK, fill.into(), bounds, 0.0);
        }
    }

    /// Bitmaps are made at the exact scale when the transform is still, and at the next of a few
    /// fixed steps while it scales, so growing text does not fill the atlas.
    fn raster_scale(&self) -> f32 {
        let (s, base) = (self.m.mean_scale(), self.scene.scale);
        if (s - base).abs() < 1e-4 {
            return base;
        }
        let steps = (s / base).max(0.05).log2() * 4.0;
        base * 2f32.powf((steps - 0.02).ceil() / 4.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn bitmap(
        &mut self,
        g: crate::text::Glyph,
        local: Vec2,
        device: Vec2,
        raster: f32,
        exact: bool,
        kind: u32,
        fill: Fill,
        bounds: Rect,
        sub: f32,
    ) {
        if exact {
            let y = if self.snap { device.y.round() } else { device.y };
            if !self.snap && (device.y - device.y.round()).abs() > 0.02 {
                self.scene.unsnapped = true
            }
            // `sub` is already in the bitmap; what is left is under a quarter pixel.
            let x = if self.snap { device.x.floor() } else { device.x - sub };
            return self.device_bitmap(g, vec2(x, y) + g.offset, kind, fill, bounds);
        }
        let k = 1.0 / raster;
        let r = rect(local.x + g.offset.x * k, local.y + g.offset.y * k, g.size.x * k, g.size.y * k);
        let mut i = self.base(r, Radii::default(), 0.0, kind);
        set_fill(&mut i, fill, bounds);
        i.uv = g.uv;
        self.scene.push(i, None);
    }

    /// A bitmap placed directly in device pixels. The fill still follows logical `bounds`.
    fn device_bitmap(&mut self, g: crate::text::Glyph, at: Vec2, kind: u32, fill: Fill, bounds: Rect) {
        let clip = self.clip_for(rect(at.x, at.y, g.size.x, g.size.y));
        let mut i = Inst {
            rect: [at.x, at.y, g.size.x, g.size.y],
            m: [1.0, 0.0, 0.0, 1.0],
            t: [0.0, 0.0, self.opacity, 0.0],
            ids: [kind, clip, 0, 0],
            uv: g.uv,
            ..Default::default()
        };
        set_fill(&mut i, fill, self.m.bounds(bounds));
        self.scene.push(i, None);
    }
}

fn set_fill(i: &mut Inst, fill: Fill, r: Rect) {
    match fill {
        Fill::Solid(c) => i.c0 = c.array(),
        Fill::Linear(p, q, a, b) => {
            (i.c0, i.c1, i.ids[2]) = (a.oklab(), b.oklab(), 1);
            i.grad = [r.x + p.x * r.w, r.y + p.y * r.h, r.x + q.x * r.w, r.y + q.y * r.h];
        }
        Fill::Radial(p, radius, a, b) => {
            (i.c0, i.c1, i.ids[2]) = (a.oklab(), b.oklab(), 2);
            i.grad = [r.x + p.x * r.w, r.y + p.y * r.h, radius, 0.0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::WHITE;

    #[test]
    fn neighbours_share_a_draw_and_images_split_it() {
        let (mut s, mut t) = (Scene::default(), TextSystem::new(false));
        s.begin(200, 200, 2.0);
        let mut p = Painter::new(&mut s, &mut t);
        let r = rect(10.0, 10.0, 20.0, 20.0);
        p.quad(Quad::new(r, WHITE));
        p.quad(Quad::new(r, WHITE));
        p.text("Hi", &TextStyle::new(12.0), vec2(10.0, 10.0), WHITE);
        p.image(ImageId(1), r, 0.0.into(), 1.0, WHITE);
        p.image(ImageId(1), r, 0.0.into(), 1.0, WHITE);
        p.image(ImageId(2), r, 0.0.into(), 1.0, WHITE);
        assert_eq!(s.ops.len(), 4);
    }

    #[test]
    fn a_clip_is_only_asked_near_its_edge() {
        let (mut s, mut t) = (Scene::default(), TextSystem::new(false));
        s.begin(400, 400, 2.0);
        let mut p = Painter::new(&mut s, &mut t);
        p.with_clip(rect(10.0, 10.0, 150.0, 150.0), 20.0.into(), [30.0, 0.0, 0.0, 0.0], |p| {
            p.quad(Quad::new(rect(60.0, 60.0, 20.0, 20.0), WHITE));
            p.quad(Quad::new(rect(60.0, 30.0, 20.0, 20.0), WHITE));
        });
        assert_eq!(s.insts.iter().map(|i| i.ids[1]).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn hidden_things_are_skipped() {
        let (mut s, mut t) = (Scene::default(), TextSystem::new(false));
        s.begin(200, 200, 2.0);
        let mut p = Painter::new(&mut s, &mut t);
        p.quad(Quad::new(rect(150.0, 0.0, 20.0, 20.0), WHITE));
        p.with_clip(rect(0.0, 0.0, 50.0, 50.0), 0.0.into(), [0.0; 4], |p| {
            p.quad(Quad::new(rect(60.0, 0.0, 20.0, 20.0), WHITE));
        });
        p.with_opacity(0.0, |p| p.quad(Quad::new(rect(0.0, 0.0, 20.0, 20.0), WHITE)));
        assert!(s.insts.is_empty());
    }
}
