// A flight through a field of soft spheres. u[0].x is the number of steps for every pixel: the work.
fn turn(a: f32) -> mat2x2f { return mat2x2f(cos(a), -sin(a), sin(a), cos(a)); }

fn shade(s: Shade) -> vec4f {
    let t = s.time;
    let flat = turn(t * 0.11) * ((s.px - 0.5 * s.size) / s.size.y);
    let way = normalize(vec3f(flat, 0.9));
    let steps = max(i32(u[0].x), 1);
    var at = vec3f(0.0, 0.0, t * 1.7);
    var light = vec3f(0.0);
    for (var i = 0; i < steps; i++) {
        let cell = floor(at);
        let p = fract(at) - 0.5;
        let place = 0.16 * sin(cell.yzx * 2.7 + cell.zxy * 1.3 + t);
        let away = length(p - place) - 0.13;
        let hue = 0.5 + 0.5 * cos(cell.z * 0.7 + cell.x * 1.9 + vec3f(0.0, 2.1, 4.2));
        light += hue * 0.016 / (0.03 + away * away * 9.0) * exp(-0.22 * (at.z - t * 1.7));
        // Always forward, so that the loop costs the same everywhere.
        at += way * max(abs(away) * 0.55, 0.03);
    }
    let c = light * 9.0 / f32(steps);
    return vec4f(c / (1.0 + c), 1.0);
}
