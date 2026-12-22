// Wrapped around a custom shader, which provides `fn shade(s: Shade) -> vec4f` and returns
// premultiplied, gamma-encoded Display P3.
@group(1) @binding(0) var<uniform> u: array<vec4f, 96>;

struct Shade {
    // 0..1 across the rectangle.
    uv: vec2f,
    // Device pixels from its top left, and its size.
    px: vec2f,
    size: vec2f,
    // Device pixels per logical pixel.
    scale: f32,
    time: f32,
}

@fragment
fn fs(in: V) -> @location(0) vec4f {
    let i = insts[in.inst];
    var cover = i.t.z;
    if i.ids.y != 0u { cover *= clip_cover(i.ids.y, in.pos.xy + g.origin); }
    let half = i.rect.zw * 0.5;
    let ppu = max(sqrt(abs(i.m.x * i.m.w - i.m.y * i.m.z)), 1e-4);
    if any(i.radii > vec4f(0.0)) {
        let d = rrect(in.local - i.rect.xy - half, half, i.radii, i.t.w);
        cover *= clamp(0.5 - d * ppu, 0.0, 1.0);
    }
    if cover <= 0.0 { discard; }
    var s: Shade;
    s.px = (in.local - i.rect.xy) * ppu;
    s.size = i.rect.zw * ppu;
    s.uv = s.px / s.size;
    s.scale = g.scale;
    s.time = g.time;
    return shade(s) * cover;
}
