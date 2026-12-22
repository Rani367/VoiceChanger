// Several bodies that flow into each other where they come close, like drops of paint.
//
// Comes after voice.wgsl, in which every `u[` has become `u[o + `: the functions there are about the body whose
// numbers start at `o`. Of the first body, u[7] says how many there are, how far they reach for each
// other in units of the largest radius, and that radius in device pixels.

const MOST = 8u;
const EACH = 12u;

var<private> near: array<u32, 8>;
var<private> count: u32;

// The point `p` as body j of the near ones sees it: relative to its middle, in its own radii (w).
fn seen_by(j: u32, p: vec3f) -> vec4f {
    o = near[j] * EACH;
    let unit = u[7].w;
    let size = u[o].z / unit;
    return vec4f((p - vec3f(u[o].x, -u[o].y, 0.0) / unit) / size, size);
}

// Joins two distances. Closer than `k` the surfaces bulge towards each other and form a neck.
fn join(a: f32, b: f32, k: f32) -> f32 {
    let h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * k * 0.25;
}

fn rough_field(p: vec3f) -> f32 {
    var d = 1e3;
    var ignored = 0.0;
    for (var j = 0u; j < count; j++) {
        let q = seen_by(j, p);
        let len = max(length(q.xyz), 1e-4);
        if (len - BOUND) * q.w > d + u[7].y { continue; }
        let shell = 0.045 + u[o + 9].y * (0.42 + 0.95 * u[o + 1].x) * 1.5 + u[o + 10].w + u[o + 1].x * 0.045;
        d = join(d, (len - bulk(q.xyz / len, &ignored) - shell) * q.w, u[7].y);
    }
    return d;
}

fn field(p: vec3f) -> f32 {
    var d = 1e3;
    for (var j = 0u; j < count; j++) {
        let q = seen_by(j, p);
        let len = max(length(q.xyz), 1e-4);
        // Too far away to matter, whatever its folds do.
        if (len - BOUND) * q.w > d + u[7].y { continue; }
        d = join(d, (len - body_at(q.xyz / len).x) * q.w, u[7].y);
    }
    return d;
}

fn shade(s: Shade) -> vec4f {
    let unit = u[7].w;
    let reach = u[7].y;
    let p = s.px * vec2f(1.0, -1.0) / unit;
    count = 0u;
    var top = 0.0;
    var back = 0.0;
    for (var b = 0u; b < min(u32(u[7].x), MOST); b++) {
        let size = u[b * EACH].z / unit;
        let away = p - u[b * EACH].xy * vec2f(1.0, -1.0) / unit;
        // As far as it can still pull at the skin of another one.
        let bound = max(size * 1.30 + reach * 1.25, size * BOUND);
        let height = bound * bound - dot(away, away);
        if height > 0.0 {
            near[count] = b;
            count++;
            top = max(top, sqrt(height));
            back = max(back, size);
        }
    }
    if count == 0u { return vec4f(0.0); }
    if count == 1u {
        // Nobody else is close: the same pixels as when it stands alone.
        o = near[0] * EACH;
        return shade_body(s.px);
    }
    let pixel = 1.0 / unit;
    let zend = -0.95 * back;
    var pos = vec3f(p, top);
    for (var i = 0; i < 14; i++) {
        let d = rough_field(pos);
        if d < 0.006 { break; }
        pos.z -= d * 0.84;
        if pos.z < zend { return vec4f(0.0); }
    }
    var closest = 1e3;
    var nearest = pos.z;
    var before = vec2f(pos.z, 1.0);
    var hit = false;
    for (var i = 0; i < 18; i++) {
        let d = field(pos);
        if d < 0.0 || (d < pixel * 0.4 && i < 2) {
            hit = true;
            if d < 0.0 && i > 0 { pos.z = mix(before.x, pos.z, before.y / (before.y - d)); }
            break;
        }
        if d < closest { closest = d; nearest = pos.z; }
        before = vec2f(pos.z, d);
        pos.z -= max(d * 0.84, (0.010 + 0.006 * f32(i)) * back);
        if pos.z < zend { break; }
    }
    var cover = 1.0;
    if !hit {
        cover = 1.0 - smoothstep(0.0, pixel * 1.5, closest);
        pos.z = nearest;
    }
    if cover <= 0.0 { return vec4f(0.0); }

    let e = 0.011;
    let k0 = vec3f(1.0, -1.0, -1.0);
    let k1 = vec3f(-1.0, -1.0, 1.0);
    let k2 = vec3f(-1.0, 1.0, -1.0);
    let k3 = vec3f(1.0, 1.0, 1.0);
    var n = k0 * field(pos + k0 * e) + k1 * field(pos + k1 * e) + k2 * field(pos + k2 * e) + k3 * field(pos + k3 * e);
    n = normalize(n);
    n = normalize(vec3f(n.xy, max(n.z, 0.02)));

    // Every body paints this point in its own way; the closer its skin, the more it counts. So the
    // colours run into each other along the necks, and one that has dived below shines through.
    var c = vec3f(0.0);
    var haze = 0.0;
    var sum = 0.0;
    for (var j = 0u; j < count; j++) {
        let q = seen_by(j, pos);
        let len = max(length(q.xyz), 1e-4);
        let sw = body_at(q.xyz / len);
        let w = exp(-max((len - sw.x) * q.w, 0.0) / (reach * 0.26)) * max(u[o].w, 1e-4);
        c += skin(q.xyz / len, n, sw, s.px) * w;
        haze += mix(1.0, smoothstep(0.02, 0.62, n.z), u[o + 1].w * 0.80) * u[o].w * w;
        sum += w;
    }
    let a = cover * haze / sum;
    return vec4f(encode(shoulder(c / sum)) * a, a);
}
