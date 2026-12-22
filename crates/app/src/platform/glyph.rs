//! The small sign in the menu bar or tray, drawn for the exact size: one voice form with its folds.
//! Its shape tells what others hear, so it also works without colour.

use vc_ui::color::{Lch, encode};

/// What others hear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hears {
    /// The app is off.
    #[default]
    Nothing,
    Voice,
    Muted,
    /// The user's real voice.
    Real,
}

/// Which colours to use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    /// Black, for menu bars that colour it themselves.
    Template,
    /// The hue of the voice, in degrees of [`Lch`].
    Hue(f32),
}

const SAMPLES: usize = 5;

/// Straight RGBA, `size` by `size`.
pub fn draw(hears: Hears, ink: Ink, size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    // One pixel, on a scale where the form has a radius of about 1.
    let px = 2.24 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let (mut cover, mut color) = (0.0, [0.0f32; 3]);
            for i in 0..SAMPLES * SAMPLES {
                let part = |k: usize| (k as f32 + 0.5) / SAMPLES as f32;
                let at = [(x as f32 + part(i % SAMPLES)) * px - 1.12, (y as f32 + part(i / SAMPLES)) * px - 1.12];
                let a = shape(hears, at, px);
                let c = paint(ink, hears, at);
                cover += a;
                (0..3).for_each(|k| color[k] += a * c[k]);
            }
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.extend(color.map(|c| byte(encode(c / f32::max(cover, 1e-6)))));
            out.push(byte(cover / (SAMPLES * SAMPLES) as f32));
        }
    }
    out
}

/// Distance to the edge of the form, negative inside.
fn form([x, y]: [f32; 2]) -> f32 {
    let (r, t) = (x.hypot(y), y.atan2(x));
    r - 0.96 * (1.0 + 0.045 * (2.0 * t + 0.9).cos() + 0.03 * (3.0 * t - 0.6).cos())
}

/// Whether there is ink. `px` keeps lines at least a pixel wide.
fn shape(hears: Hears, at @ [x, y]: [f32; 2], px: f32) -> f32 {
    let edge = form(at);
    // Across the folds, and along them: they rise to the right and bend like the form itself.
    let (across, along) = (0.94 * y + 0.34 * x, 0.94 * x - 0.34 * y);
    let folds = [-0.40f32, 0.06, 0.50].iter().any(|c| {
        let bend = across - c + 0.20 * along * along - 0.05;
        bend.abs() < f32::max(0.082, 0.55 * px) * (1.0 - 0.35 * along)
    });
    let line = f32::max(0.17, 1.1 * px);
    // From the lower left to the upper right, as on every muted microphone.
    let slash = (x + y) / 2f32.sqrt();
    let on = match hears {
        Hears::Nothing => edge < 0.0 && edge > -line,
        Hears::Voice => edge < 0.0 && !folds,
        // Folds and a line across them would be too much at this size.
        Hears::Muted => (edge < 0.0 && slash.abs() > 1.35 * line) || (slash.abs() < 0.5 * line && x.hypot(y) < 1.1),
        // Smooth, without a voice's folds: a ring with a heart.
        Hears::Real => (edge < 0.0 && edge > -line) || x.hypot(y) < 0.46,
    };
    f32::from(on)
}

/// Linear light.
fn paint(ink: Ink, hears: Hears, [x, y]: [f32; 2]) -> [f32; 3] {
    let hue = match (ink, hears) {
        // The colour of a warning, in the menu bar too: the only sign there that is not a template.
        (_, Hears::Real) => 55.0,
        (Ink::Template, _) => return [0.0; 3],
        (Ink::Hue(h), _) => h,
    };
    let quiet = matches!(hears, Hears::Nothing | Hears::Muted);
    let light = 0.5 - 0.35 * y - 0.2 * x;
    // The quiet signs keep enough contrast on a light and on a dark taskbar.
    let c = if quiet { Lch(0.60, 0.035, hue) } else { Lch(0.66 + 0.16 * light, 0.15, hue + 24.0 * light) };
    srgb(c)
}

/// OKLCH to linear sRGB, clipped.
fn srgb(c: Lch) -> [f32; 3] {
    let [l, a, b] = c.lab();
    let cube = |a_: f32, b_: f32| (l + a_ * a + b_ * b).powi(3);
    let (l, m, s) = (cube(0.396_337_78, 0.215_803_76), cube(-0.105_561_35, -0.063_854_17), cube(-0.089_484_18, -1.291_485_5));
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
    .map(|x| x.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Hears; 4] = [Hears::Nothing, Hears::Voice, Hears::Muted, Hears::Real];

    fn alpha(h: Hears, size: u32) -> Vec<u8> {
        draw(h, Ink::Template, size).as_chunks::<4>().0.iter().map(|p| p[3]).collect()
    }

    /// Without colour, at the smallest size, every state still looks different from the others.
    #[test]
    fn shapes_differ() {
        for size in [16, 36] {
            for (i, a) in ALL.iter().enumerate() {
                for b in &ALL[..i] {
                    let (x, y) = (alpha(*a, size), alpha(*b, size));
                    let changed = x.iter().zip(&y).filter(|(p, q)| p.abs_diff(**q) > 128).count();
                    assert!(changed > x.len() / 12, "{a:?} and {b:?} at {size}: {changed}");
                }
            }
        }
    }

    #[test]
    fn stays_inside_and_uses_its_colours() {
        for h in ALL {
            let a = alpha(h, 32);
            assert!((0..32).all(|i| a[i] == 0 && a[31 * 32 + i] == 0 && a[i * 32] == 0 && a[i * 32 + 31] == 0), "{h:?} is cut off");
            let coloured = draw(h, Ink::Template, 32).as_chunks::<4>().0.iter().any(|p| p[3] > 0 && p[..3] != [0, 0, 0]);
            assert_eq!(coloured, h == Hears::Real, "only the real voice breaks out of the template");
        }
        // Red for deep voices, blue for high ones.
        let mean = |hue| draw(Hears::Voice, Ink::Hue(hue), 32).as_chunks::<4>().0.iter().filter(|p| p[3] > 200).fold([0u32; 3], |s, p| [0, 1, 2].map(|i| s[i] + p[i] as u32));
        let ([r, _, b], [r2, _, b2]) = (mean(20.0), mean(260.0));
        assert!(r > b && b2 > r2);
    }
}
