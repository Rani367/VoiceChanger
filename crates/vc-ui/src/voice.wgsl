// The look of a voice: a living, glossy, folded body. Its colour is pitch, its folds are as fine
// as the voice is high, its skin is as rough as the voice is gritty and as soft as it is breathy.
//
// u[0] centre x, y, radius (device pixels), presence
// u[1] level, pitch, grit, breath
// u[2] slow phase, wave phase, live, seed
// u[3..7] body, light, deep, room (linear Display P3); u[3].w gloss
// u[7] -, -, card foot, -
// u[8] width, height, squareness exponent, swell size
// u[9] fold frequency, fold height, crease, twist
// u[10] lean, tilt, swell frequency, tooth
// u[11] strength of the second and third fold sources

const BOUND = 1.42;

fn gy(p: vec3f) -> f32 { return dot(sin(p), cos(p.yzx)) * 0.5; }
fn hash(q: vec2f) -> f32 {
    var p = fract(q * vec2f(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}
// Leaves mid-tones where they were picked and rolls highlights off.
fn shoulder(c: vec3f) -> vec3f { return select(0.6 + (1.0 - exp(-(c - 0.6) / 0.4)) * 0.4, c, c < vec3f(0.6)); }

// The body without its folds: a leaning cushion with one slow swell. Returns the radius in
// direction n; q carries the swell on to the folds.
fn bulk(n: vec3f, swell: ptr<function, f32>) -> f32 {
    let lean = u[10].x;
    let c = cos(lean);
    let s = sin(lean);
    let a = vec3f(c * n.x + s * n.y, c * n.y - s * n.x, n.z);
    let e = abs(a) / vec3f(u[8].x, u[8].y, 0.94);
    let k = u[8].z;
    let t = pow(e + 1e-4, vec3f(k));
    let base = pow(t.x + t.y + t.z, -1.0 / k);
    let seed = u[2].w;
    let q = n * u[10].z + vec3f(seed, u[2].x * 0.42, seed * 1.7 + u[2].x * 0.27);
    *swell = gy(q + 0.95 * gy(q * 1.25 + 1.7));
    return base * (1.0 + *swell * u[8].w);
}

fn crest(x: f32) -> f32 { return mix(cos(x), 1.0 - 2.0 * abs(sin(x * 0.5)), u[9].z); }

// Radius in direction n (x) and the height of the folds alone (y). The folds are waves from
// sources beyond the visible edge, so they cross the face as arcs and interfere: that pattern is
// the voice's print.
fn body_at(n: vec3f) -> vec2f {
    var swell = 0.0;
    let r = bulk(n, &swell);
    let s = u[2].w;
    let k = u[9].x;
    let turn = u[10].y;
    let co = cos(turn);
    let si = sin(turn);
    let a = normalize(vec3f(co * -0.85 - si * 0.75, co * 0.75 - si * 0.85, -0.25));
    let b = normalize(vec3f(co * 0.85 - si * 0.30, co * 0.30 + si * 0.85, -0.45));
    let c = normalize(vec3f(si * 1.0, -co, -0.20));
    let bend = swell * u[9].w;
    let da = length(n - a);
    let db = length(n - b);
    let dc = length(n - c);
    var w = crest(da * k + bend - u[2].y) * exp(-da * 0.24)
        + crest(db * k * 0.82 - bend - u[2].y * 0.83 + s) * exp(-db * 0.85) * u[11].x
        + crest(dc * k * 1.21 + bend - u[2].y * 1.14) * exp(-dc * 1.05) * u[11].y;
    // The folds calm towards the outline, so the silhouette stays one clean line.
    w *= smoothstep(0.02, 0.70, n.z);
    var d = w * u[9].y * (0.42 + 0.95 * u[1].x);
    let rough = n * 8.0 + swell * 3.0;
    d += u[10].w * (gy(rough) + 0.6 * gy(rough * 2.3 + 1.0));
    return vec2f(r + d + u[1].x * 0.045, w);
}

fn shade_body(px: vec2f) -> vec4f {
    let p = (px - u[0].xy) / u[0].z * vec2f(1.0, -1.0);
    let pixel = 1.0 / u[0].z;
    let rho2 = dot(p, p);
    if rho2 > BOUND * BOUND { return vec4f(0.0); }
    var pos = vec3f(p, sqrt(BOUND * BOUND - rho2));
    // Leaning bodies bulge out behind the plane through their middle.
    let zend = -0.95;
    // First to a shell just above the highest fold with the cheap half of the shape, then the
    // last stretch with all of it.
    let shell = 0.045 + u[9].y * (0.42 + 0.95 * u[1].x) * 1.5 + u[10].w + u[1].x * 0.045;
    var ignored = 0.0;
    for (var i = 0; i < 12; i++) {
        let len = length(pos);
        let d = len - bulk(pos / len, &ignored) - shell;
        if d < 0.006 { break; }
        pos.z -= d * 0.84;
        if pos.z < zend { return vec4f(0.0); }
    }
    // How near a ray that misses came, and where: that is what softens the outline.
    var closest = 1e3;
    var nearest = pos.z;
    var older = vec2f(pos.z + 0.1, 2.0);
    var before = vec2f(pos.z, 1.0);
    var hit = false;
    for (var i = 0; i < 14; i++) {
        let len = length(pos);
        let d = len - body_at(pos / len).x;
        if d < 0.0 || (d < pixel * 0.4 && i < 2) {
            hit = true;
            // Stepped through the skin: go back to where the last two distances say it is.
            if d < 0.0 && i > 0 { pos.z = mix(before.x, pos.z, before.y / (before.y - d)); }
            break;
        }
        if d < closest { closest = d; nearest = pos.z; }
        if i > 1 && d > before.y && before.y < older.y {
            // The nearest point lies between the steps; a parabola through three of them finds it.
            let x = vec2f(older.x - before.x, pos.z - before.x);
            let y = vec2f(older.y - before.y, d - before.y) / x;
            let k = (y.x - y.y) / (x.x - x.y);
            let l = y.x - k * x.x;
            let low = before.y - l * l / max(4.0 * k, 1e-4);
            if low < closest { closest = max(low, 0.0); nearest = before.x - l / max(2.0 * k, 1e-4); }
        }
        older = before;
        before = vec2f(pos.z, d);
        // Rays that graze a flank would creep; make them take bolder and bolder steps.
        pos.z -= max(d * 0.86, 0.010 + 0.008 * f32(i));
        if pos.z < zend { break; }
    }
    var cover = 1.0;
    if !hit {
        cover = 1.0 - smoothstep(0.0, pixel * 1.5, closest);
        pos.z = nearest;
    }
    if cover <= 0.0 { return vec4f(0.0); }

    let n0 = normalize(pos);
    let sw = body_at(n0);
    let e = 0.011;
    let k0 = vec3f(1.0, -1.0, -1.0);
    let k1 = vec3f(-1.0, -1.0, 1.0);
    let k2 = vec3f(-1.0, 1.0, -1.0);
    let k3 = vec3f(1.0, 1.0, 1.0);
    let p0 = pos + k0 * e;
    let p1 = pos + k1 * e;
    let p2 = pos + k2 * e;
    let p3 = pos + k3 * e;
    var n = k0 * (length(p0) - body_at(normalize(p0)).x) + k1 * (length(p1) - body_at(normalize(p1)).x)
        + k2 * (length(p2) - body_at(normalize(p2)).x) + k3 * (length(p3) - body_at(normalize(p3)).x);
    n = normalize(n);
    n = normalize(vec3f(n.xy, max(n.z, 0.02)));

    let c = skin(n0, n, sw, px);
    // Breathy voices dissolve at the edge.
    let haze = mix(1.0, smoothstep(0.02, 0.62, n.z), u[1].w * 0.80);
    let a = cover * haze * u[0].w;
    return vec4f(encode(shoulder(c)) * a, a);
}

// The colour of the surface in direction n0 from the middle, with the normal n. sw is what body_at says there.
fn skin(n0: vec3f, n: vec3f, sw: vec2f, px: vec2f) -> vec3f {
    let level = u[1].x;
    let body = u[3].rgb;
    let light = u[4].rgb;
    let deep = u[5].rgb;
    let wave = clamp(sw.y, -1.0, 1.0);
    // Pigment follows the form: deep in the troughs, light where the swell turns to the lamp.
    let hh = clamp((sw.x - 1.0 - level * 0.045) * 5.0, -1.0, 1.0);
    let drift = gy(n0 * 1.7 + vec3f(u[2].w * 0.7, u[2].x * 0.25, hh * 0.5));
    let m = smoothstep(-0.80, 0.70, hh * 0.45 + n.y * 0.35 - n.x * 0.25 + drift * 0.55 + wave * 0.12);
    var base = mix(deep * 1.1, body, m);
    base = mix(base, light, smoothstep(0.35, 1.30, hh * 0.30 + n.y * 0.55 - n.x * 0.45 + drift * 0.50 + wave * 0.20));

    // One lamp, high and to the left, with a real terminator.
    let lamp_at = normalize(vec3f(-0.62, 0.70, 0.36));
    let wrap = clamp((dot(n, lamp_at) + 0.30) / 1.30, 0.0, 1.0);
    var c = mix(deep * 1.6, base, smoothstep(0.02, 0.42, wrap)) * (pow(wrap, 1.7) * (1.50 + 0.30 * level) + 0.035);
    // Light that entered the body leaves on the far side, in the body's own colour.
    let back = pow(clamp(dot(n, normalize(vec3f(0.78, -0.60, 0.12))), 0.0, 1.0), 3.2);
    c += mix(body, light, 0.10) * back * (0.46 + 0.85 * level);
    // Inside, the voice itself: troughs are thinner and let more of it out.
    let inner = (0.05 + 0.10 * u[2].z + 0.80 * level) * (0.55 - 0.45 * wave);
    c += body * inner * pow(n.z, 1.4) * 0.60;

    // Skin: a softbox along the crests, one lamp glint, a rim on the lit side.
    let refl = reflect(vec3f(0.0, 0.0, -1.0), n);
    let gloss = u[3].w;
    let sheen = pow(clamp(dot(refl, normalize(vec3f(-0.48, 0.78, 0.40))), 0.0, 1.0), 7.0);
    c += mix(light, vec3f(1.0), 0.35) * sheen * (0.10 + 0.26 * gloss);
    let box = smoothstep(0.10, 0.02, abs(refl.x * 0.85 + refl.y * 0.10 + 0.52)) * smoothstep(0.05, 0.35, refl.y) * smoothstep(0.98, 0.70, refl.y);
    c += mix(light, vec3f(1.0), 0.6) * box * 0.34 * gloss * gloss;
    let lamp = clamp(dot(refl, lamp_at), 0.0, 1.0);
    c += vec3f(1.0, 0.985, 0.96) * (pow(lamp, 170.0) * 1.25 * gloss + pow(lamp, 34.0) * 0.18 * (0.3 + gloss));
    let sky = clamp(n.y * 0.65 - n.x * 0.45 + 0.35, 0.0, 1.0);
    c += mix(body, light, sky * 0.9) * pow(1.0 - n.z, 2.6) * (0.10 + 0.82 * sky);

    // Gritty voices have tooth.
    let grain = hash(floor(px * 0.85) + 3.0) - 0.5;
    return c * (1.0 + grain * (0.04 + 0.22 * u[1].z));
}

// The room the body lights: never a flat fill.
fn shade_room(px: vec2f, size: vec2f) -> vec3f {
    let r = length((px - u[0].xy) / u[0].z);
    let t = u[2].x;
    let s = px / size.y;
    let w1 = 0.5 + 0.5 * gy(vec3f(s * 1.9 + vec2f(t * 0.05, 0.3), t * 0.08));
    let w2 = 0.5 + 0.5 * gy(vec3f(s.yx * 1.5 + 4.0, 2.0 - t * 0.06));
    let level = u[1].x;
    var c = u[6].rgb * (0.50 + 0.50 * w1) + u[5].rgb * 0.060 * w2;
    let glow = exp(-max(r - 0.72, 0.0) * 1.9);
    let wide = 1.0 / (1.0 + r * r * 0.9);
    let ring = 1.0 + level * 0.45 * sin(r * mix(7.0, 18.0, u[1].y) - u[2].y) * exp(-r * 0.9);
    let power = (0.55 + 0.45 * u[2].z + 0.9 * level) * u[0].w;
    c += mix(u[5].rgb, u[3].rgb, 0.55) * glow * 0.24 * power * ring;
    c += mix(u[3].rgb, u[4].rgb, 0.25) * wide * 0.055 * power;
    let uv = px / size;
    c *= 1.0 - 0.30 * smoothstep(0.35, 1.15, length((uv - vec2f(0.36, 0.45)) * vec2f(0.95, 1.0)));
    return c;
}
