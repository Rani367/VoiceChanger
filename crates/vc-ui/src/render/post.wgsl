// Blurs, and the last step from the picture to the window.
struct Post {
    // Texels to read: offset and size in the source, both 0..1.
    src: vec4f,
    // One texel times direction; sigma in texels; how to output.
    step: vec2f,
    sigma: f32,
    mode: u32,
    // Largest and smallest source position that holds valid texels.
    lo: vec2f,
    hi: vec2f,
}
@group(0) @binding(0) var<uniform> u: Post;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> V {
    let q = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    var o: V;
    o.pos = vec4f(q.x * 2.0 - 1.0, 1.0 - q.y * 2.0, 0.0, 1.0);
    o.uv = u.src.xy + q * u.src.zw;
    return o;
}

fn at(uv: vec2f) -> vec4f { return textureSampleLevel(tex, samp, clamp(uv, u.lo, u.hi), 0.0); }

// Half size. `step` is one source texel; the wide tent keeps moving content from shimmering.
@fragment
fn down(in: V) -> @location(0) vec4f {
    let s = u.step;
    var c = at(in.uv) * 4.0;
    c += at(in.uv + vec2f(-1.0, -1.0) * s);
    c += at(in.uv + vec2f(1.0, -1.0) * s);
    c += at(in.uv + vec2f(-1.0, 1.0) * s);
    c += at(in.uv + vec2f(1.0, 1.0) * s);
    return c / 8.0;
}

// One direction of a Gaussian, two texels per sample.
@fragment
fn blur(in: V) -> @location(0) vec4f {
    let k = -0.5 / (u.sigma * u.sigma);
    var sum = at(in.uv);
    var weight = 1.0;
    for (var n = 0; n < 7; n++) {
        let a = f32(n) * 2.0 + 1.0;
        let b = a + 1.0;
        let wa = exp(k * a * a);
        let wb = exp(k * b * b);
        let w = wa + wb;
        let o = (a * wa + b * wb) / max(w, 1e-9) * u.step;
        sum += (at(in.uv + o) + at(in.uv - o)) * w;
        weight += 2.0 * w;
    }
    return sum / weight;
}

fn encode(c: vec3f) -> vec3f {
    let x = max(c, vec3f(0.0));
    return select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3f(0.0031308));
}
fn decode(c: vec3f) -> vec3f {
    let x = max(c, vec3f(0.0));
    return select(pow((x + 0.055) / 1.055, vec3f(2.4)), x / 12.92, x <= vec3f(0.04045));
}

// The finished picture onto the window. Mode 0: the window is Display P3. Mode 1: it is sRGB, so
// colours outside it are eased in rather than clipped, which would shift their hue. Mode 2: linear
// scRGB, where values outside sRGB survive and `sigma` scales white to the system's level.
@fragment
fn present(in: V) -> @location(0) vec4f {
    let c = textureLoad(tex, vec2i(in.pos.xy), 0).rgb;
    if u.mode == 0u { return vec4f(c, 1.0); }
    let p = decode(c);
    let s = vec3f(
        1.2249401 * p.r - 0.2249402 * p.g,
        -0.0420570 * p.r + 1.0420570 * p.g,
        -0.0196376 * p.r - 0.0786360 * p.g + 1.0982736 * p.b);
    if u.mode == 2u { return vec4f(s * u.sigma, 1.0); }
    // Pull towards grey of the same lightness by just enough to fit.
    let grey = dot(p, vec3f(0.2289, 0.6917, 0.0793));
    let low = min(min(s.r, s.g), s.b);
    let high = max(max(s.r, s.g), s.b);
    var k = 1.0;
    if low < 0.0 { k = min(k, grey / max(grey - low, 1e-5)); }
    if high > 1.0 { k = min(k, (1.0 - grey) / max(high - grey, 1e-5)); }
    let q = floor(in.pos.xy);
    let noise = fract(52.9829189 * fract(dot(q, vec2f(0.06711056, 0.00583715)))) - 0.5;
    return vec4f(encode(mix(vec3f(grey), s, k)) + noise / 255.0, 1.0);
}
