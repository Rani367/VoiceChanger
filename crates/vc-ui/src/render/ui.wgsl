// Everything but custom shaders. One entry point per kind of thing, so that a flat rectangle does
// not pay for glass; all share one vertex shader and one list of instances.
@group(1) @binding(0) var image_tex: texture_2d<f32>;

fn paint(n: u32, p: vec2f, pos: vec2f) -> vec4f {
    if insts[n].ids.z == 0u { return insts[n].c0; }
    let i = insts[n];
    var t = 0.0;
    if i.ids.z == 1u {
        let d = i.grad.zw - i.grad.xy;
        t = dot(p - i.grad.xy, d) / max(dot(d, d), 1e-4);
    } else {
        t = length(p - i.grad.xy) / max(i.grad.z, 1e-4);
    }
    let c = mix(i.c0, i.c1, clamp(t, 0.0, 1.0));
    return vec4f(oklab_to_p3(c.xyz) + dither(pos) / 255.0, c.w);
}

fn erf(x: vec2f) -> vec2f {
    let s = sign(x);
    let a = abs(x);
    var r = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    r *= r;
    return s - s / (r * r);
}

// Gaussian-blurred rounded rectangle: exact across, four samples down.
fn blurred(p: vec2f, half: vec2f, r: f32, sigma: f32) -> f32 {
    let low = p.y - half.y;
    let high = p.y + half.y;
    let start = clamp(-3.0 * sigma, low, high);
    let end = clamp(3.0 * sigma, low, high);
    let step = (end - start) / 6.0;
    var y = start + step * 0.5;
    var sum = 0.0;
    for (var n = 0; n < 6; n++) {
        let delta = min(half.y - r - abs(p.y - y), 0.0);
        let curved = half.x - r + sqrt(max(0.0, r * r - delta * delta));
        let e = 0.5 + 0.5 * erf((p.x + vec2f(-curved, curved)) * (0.70710678 / sigma));
        sum += (e.y - e.x) * exp(-y * y / (2.0 * sigma * sigma)) * step / (sigma * 2.5066283);
        y += step;
    }
    return clamp(sum, 0.0, 1.0);
}

// B-spline filter: a small blurred picture stretched over many pixels stays smooth.
fn bicubic(uv: vec2f) -> vec4f {
    let size = vec2f(textureDimensions(image_tex));
    let x = uv * size - 0.5;
    let f = fract(x);
    let i = floor(x);
    let w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let w2 = 1.0 - w0 - w1 - w3;
    let s0 = w0 + w1;
    let s1 = w2 + w3;
    let a = (i - 0.5 + w1 / s0) / size;
    let b = (i + 1.5 + w3 / s1) / size;
    return (textureSampleLevel(image_tex, samp, a, 0.0) * s0.x + textureSampleLevel(image_tex, samp, vec2f(b.x, a.y), 0.0) * s1.x) * s0.y
        + (textureSampleLevel(image_tex, samp, vec2f(a.x, b.y), 0.0) * s0.x + textureSampleLevel(image_tex, samp, b, 0.0) * s1.x) * s1.y;
}

// Opacity and clips; what every kind of thing starts with.
fn seen(n: u32, pos: vec2f) -> f32 {
    var cover = insts[n].t.z;
    let clip = insts[n].ids.y;
    if clip != 0u { cover *= clip_cover(clip, pos); }
    return cover;
}

fn pixels_per_unit(n: u32) -> f32 {
    let m = insts[n].m;
    return max(sqrt(abs(m.x * m.w - m.y * m.z)), 1e-4);
}

// How much of the pixel the rounded rectangle covers, and the distance to its edge.
struct Edge { cover: f32, d: f32, ppu: f32 }
fn edge(n: u32, p: vec2f) -> Edge {
    let ppu = pixels_per_unit(n);
    let half = insts[n].rect.zw * 0.5;
    let d = rrect(p, half, insts[n].radii, insts[n].t.w);
    return Edge(clamp(0.5 - d * ppu, 0.0, 1.0), d, ppu);
}

fn centred(in: V) -> vec2f {
    let r = insts[in.inst].rect;
    return in.local - r.xy - r.zw * 0.5;
}

@fragment
fn fs_quad(in: V) -> @location(0) vec4f {
    let n = in.inst;
    let pos = in.pos.xy + g.origin;
    let p = centred(in);
    let e = edge(n, p);
    let shape = e.cover * seen(n, pos);
    var c = paint(n, in.local, pos);
    c = vec4f(c.rgb * c.w, c.w);
    let border = insts[n].misc.x;
    if border > 0.0 {
        // Hairlines never get thinner than one device pixel.
        let w = max(border, 1.0 / e.ppu);
        let inner = clamp(0.5 - (e.d + w) * e.ppu, 0.0, 1.0);
        if inner < 1.0 {
            let b = mix(insts[n].border0, insts[n].border1, clamp(p.y / insts[n].rect.w + 0.5, 0.0, 1.0));
            let a = b.w * (1.0 - inner);
            c = vec4f(b.rgb * a, a) + c * (1.0 - a);
        }
    }
    return c * shape;
}

@fragment
fn fs_shadow(in: V) -> @location(0) vec4f {
    let i = insts[in.inst];
    let pos = in.pos.xy + g.origin;
    // A shadow never shows through the thing that casts it.
    let ppu = pixels_per_unit(in.inst);
    let own = i.uv.zw * 0.5;
    let inside = clamp(0.5 - rrect(in.local - i.uv.xy - own, own, i.border0, i.t.w) * ppu, 0.0, 1.0);
    if inside >= 1.0 { discard; }
    let half = i.rect.zw * 0.5;
    let r = min(max(i.radii.x, i.radii.z), min(half.x, half.y));
    let a = blurred(centred(in), half, r, i.misc.y) * i.c0.w * seen(in.inst, pos) * (1.0 - inside);
    // Wide shadows are faint gradients; without noise they band.
    return vec4f(i.c0.rgb * a, a + dither(pos) / 255.0 * step(0.002, a));
}

@fragment
fn fs_glyph(in: V) -> @location(0) vec4f {
    let n = in.inst;
    let pos = in.pos.xy + g.origin;
    let cover = seen(n, pos);
    let r = insts[n].rect;
    let area = insts[n].uv;
    let uv = area.xy + (in.local - r.xy) / r.zw * area.zw;
    if insts[n].ids.x == COLOR_GLYPH {
        let c = textureSampleLevel(color_tex, samp, uv / vec2f(textureDimensions(color_tex)), 0.0);
        return vec4f(c.rgb * c.a, c.a) * cover * insts[n].c0.w;
    }
    let c = paint(n, in.local, pos);
    var a = textureSampleLevel(mask_tex, samp, uv / vec2f(textureDimensions(mask_tex)), 0.0).r;
    // Light text on dark looks thin when blended in gamma space; give its edges some weight.
    let light = dot(c.rgb, vec3f(0.3, 0.6, 0.1));
    a = pow(a, mix(1.08, 1.0 / g.text_boost, light));
    a *= c.w * cover;
    return vec4f(c.rgb * a, a);
}

// Images, layers, and the pictures of cached shaders.
@fragment
fn fs_picture(in: V) -> @location(0) vec4f {
    let n = in.inst;
    let kind = insts[n].ids.x;
    let pos = in.pos.xy + g.origin;
    let area = insts[n].uv;
    let cover = seen(n, pos);
    if kind == LAYER {
        return textureSampleLevel(image_tex, samp, (pos - area.xy) * area.zw, 0.0) * cover;
    }
    let p = centred(in);
    let shape = edge(n, p).cover * cover;
    let size = vec2f(textureDimensions(image_tex));
    let r = insts[n].rect;
    if kind == CACHED {
        // Stay half a pixel inside what was drawn; the picture may be larger.
        let at = clamp((in.local - r.xy) / r.zw * area.xy, vec2f(0.5), area.xy - 0.5) / size;
        var c: vec4f;
        if insts[n].misc.x > 0.5 { c = bicubic(at); } else { c = textureSampleLevel(image_tex, samp, at, 0.0); }
        return vec4f(c.rgb + dither(pos) / 255.0 * c.a, c.a) * shape;
    }
    let k = min(size.x / r.z, size.y / r.w) / max(insts[n].misc.z, 0.01);
    let tint = insts[n].c0;
    return textureSampleLevel(image_tex, samp, 0.5 + p * k / size, 0.0) * vec4f(tint.rgb, 1.0) * (tint.w * shape);
}

@fragment
fn fs_glass(in: V) -> @location(0) vec4f {
    let i = insts[in.inst];
    let pos = in.pos.xy + g.origin;
    let half = i.rect.zw * 0.5;
    let p = centred(in);
    let at = edge(in.inst, p);
    let shape = at.cover * seen(in.inst, pos);
    if shape <= 0.0 { discard; }
    let e = 0.75;
    let n0 = vec2f(
        rrect(p + vec2f(e, 0.0), half, i.radii, i.t.w) - rrect(p - vec2f(e, 0.0), half, i.radii, i.t.w),
        rrect(p + vec2f(0.0, e), half, i.radii, i.t.w) - rrect(p - vec2f(0.0, e), half, i.radii, i.t.w));
    let n = n0 / max(length(n0), 1e-4);
    // The rim is a lens: near the edge the picture is pulled in from further inside.
    let depth = clamp(1.0 + at.d / max(i.misc.w, 1e-3), 0.0, 1.0);
    let q = pos - n * depth * depth * i.misc.w * at.ppu * 1.6;
    var c = bicubic((q - i.uv.xy) * i.uv.zw).rgb;
    let grey = dot(c, vec3f(0.25, 0.65, 0.10));
    c = max(mix(vec3f(grey), c, i.misc.z), vec3f(0.0));
    c = mix(c, i.c0.rgb, i.c0.w);
    // Light from the top left catches the edge, and a little leaves at the opposite corner.
    let hair = 1.0 - clamp(abs(at.d * at.ppu + 0.9) / (0.55 * g.scale + 0.45), 0.0, 1.0);
    let facing = dot(n, normalize(vec2f(-0.5, -0.86)));
    let caught = 0.10 + 0.42 * pow(max(facing, 0.0), 1.6) + 0.16 * pow(max(-facing, 0.0), 3.0);
    let glow = depth * depth * depth * (0.05 + 0.05 * facing);
    c += (hair * caught + max(glow, 0.0)) * i.misc.x;
    c += dither(pos) / 255.0;
    return vec4f(c, 1.0) * shape;
}
