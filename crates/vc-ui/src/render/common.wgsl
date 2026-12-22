// Shared by every pass that draws into the picture. Colours are gamma-encoded Display P3.

struct Globals {
    size: vec2f,
    scale: f32,
    time: f32,
    seed: f32,
    text_boost: f32,
    // Where this target's top left sits in the window, in device pixels.
    origin: vec2f,
}

struct Inst {
    rect: vec4f,
    radii: vec4f,
    m: vec4f,
    t: vec4f,
    c0: vec4f,
    c1: vec4f,
    grad: vec4f,
    border0: vec4f,
    border1: vec4f,
    uv: vec4f,
    misc: vec4f,
    ids: vec4u,
}

struct Clip {
    rect: vec4f,
    radii: vec4f,
    m: vec4f,
    t: vec4f,
    fade: vec4f,
}

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> insts: array<Inst>;
@group(0) @binding(2) var<storage, read> clips: array<Clip>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var mask_tex: texture_2d<f32>;
@group(0) @binding(5) var color_tex: texture_2d<f32>;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) inst: u32,
}

const QUAD = 0u;
const SHADOW = 1u;
const MASK = 2u;
const COLOR_GLYPH = 3u;
const IMAGE = 4u;
const GLASS = 5u;
const LAYER = 6u;
const CACHED = 8u;

@vertex
fn vs(@builtin(vertex_index) v: u32, @builtin(instance_index) index: u32) -> V {
    let i = insts[index];
    let ppu = max(sqrt(abs(i.m.x * i.m.w - i.m.y * i.m.z)), 1e-4);
    var grow = 0.0;
    if i.ids.x == SHADOW { grow = i.misc.y * 3.0; }
    if i.ids.x <= SHADOW || i.ids.x == IMAGE || i.ids.x >= GLASS { grow += 1.0 / ppu; }
    let corner = vec2f(f32(v & 1u), f32(v >> 1u));
    var p = mix(i.rect.xy - grow, i.rect.xy + i.rect.zw + grow, corner);
    // Outlines and shadows are drawn in bands around the hole in their middle.
    if i.ids.w != 0u { p = i.grad.xy + corner * i.grad.zw; }
    let d = i.m.xy * p.x + i.m.zw * p.y + i.t.xy - g.origin;
    var o: V;
    o.pos = vec4f(d.x / g.size.x * 2.0 - 1.0, 1.0 - d.y / g.size.y * 2.0, 0.0, 1.0);
    o.local = p;
    o.inst = index;
    return o;
}

fn encode(c: vec3f) -> vec3f {
    let x = max(c, vec3f(0.0));
    return select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3f(0.0031308));
}
fn decode(c: vec3f) -> vec3f {
    let x = max(c, vec3f(0.0));
    return select(pow((x + 0.055) / 1.055, vec3f(2.4)), x / 12.92, x <= vec3f(0.04045));
}

// Interleaved gradient noise in -0.5..0.5, enough to hide the steps of an 8-bit picture.
fn dither(p: vec2f) -> f32 {
    let q = floor(p) + 5.588238 * g.seed;
    return fract(52.9829189 * fract(dot(q, vec2f(0.06711056, 0.00583715)))) - 0.5;
}

fn oklab_to_p3(c: vec3f) -> vec3f {
    let l = c.x + 0.39633778 * c.y + 0.21580376 * c.z;
    let m = c.x - 0.10556135 * c.y - 0.06385417 * c.z;
    let s = c.x - 0.08948418 * c.y - 1.2914855 * c.z;
    let l3 = l * l * l;
    let m3 = m * m * m;
    let s3 = s * s * s;
    let r = 4.0767417 * l3 - 3.3077116 * m3 + 0.23096994 * s3;
    let gr = -1.268438 * l3 + 2.6097574 * m3 - 0.3413194 * s3;
    let b = -0.004196086 * l3 - 0.7034186 * m3 + 1.7076147 * s3;
    return encode(vec3f(
        0.82246196 * r + 0.17753804 * gr,
        0.0331942 * r + 0.9668058 * gr,
        0.01708263 * r + 0.07239744 * gr + 0.91051996 * b));
}

// Signed distance to a rounded rectangle whose corners bend from circular (smoothing 0) to a
// superellipse. `half` is half the size, `p` is relative to the centre.
fn rrect(p: vec2f, half: vec2f, radii: vec4f, smoothing: f32) -> f32 {
    let side = select(radii.xw, radii.yz, p.x > 0.0);
    let r = select(side.x, side.y, p.y > 0.0);
    let limit = min(half.x, half.y);
    if r <= 0.0 {
        let q = abs(p) - half;
        return min(max(q.x, q.y), 0.0) + length(max(q, vec2f(0.0)));
    }
    // Pills stay round; there is no room to smooth them.
    let room = clamp((limit - r) / max(r * 0.35, 1e-3), 0.0, 1.0);
    let s = smoothing * room;
    let rr = min(r * (1.0 + 0.45 * s), limit);
    let q = abs(p) - half + rr;
    let m = max(q, vec2f(0.0));
    if s <= 0.0 || m.x <= 0.0 || m.y <= 0.0 {
        return min(max(q.x, q.y), 0.0) + length(m) - rr;
    }
    let n = 2.0 + 1.1 * s;
    let u = m / rr;
    let a = pow(u, vec2f(n));
    let len = pow(a.x + a.y, 1.0 / n);
    // Divide by the gradient's length so that the value is a true distance near the edge.
    let grad = pow(u, vec2f(n - 1.0)) / pow(max(len, 1e-4), n - 1.0);
    return (len - 1.0) * rr / max(length(grad), 0.5);
}

fn clip_cover(start: u32, pos: vec2f) -> f32 {
    var id = i32(start);
    var cover = 1.0;
    for (var n = 0; n < 8; n++) {
        if id <= 0 { break; }
        let c = clips[id];
        let p = c.m.xy * pos.x + c.m.zw * pos.y + c.t.xy;
        let ppu = 1.0 / max(sqrt(abs(c.m.x * c.m.w - c.m.y * c.m.z)), 1e-4);
        let half = c.rect.zw * 0.5;
        let d = rrect(p - c.rect.xy - half, half, c.radii, c.t.z);
        cover *= clamp(0.5 - d * ppu, 0.0, 1.0);
        if any(c.fade > vec4f(0.0)) {
            let q = p - c.rect.xy;
            let edge = vec4f(q.y, c.rect.z - q.x, c.rect.w - q.y, q.x);
            let f = select(vec4f(1.0), clamp(edge / max(c.fade, vec4f(1e-3)), vec4f(0.0), vec4f(1.0)), c.fade > vec4f(0.0));
            let e = f * f * (3.0 - 2.0 * f);
            cover *= e.x * e.y * e.z * e.w;
        }
        id = i32(c.t.w);
    }
    return cover;
}
