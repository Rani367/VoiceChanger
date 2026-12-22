//! Draws the app's icon with the app's own renderer: one voice form on its way from one voice to
//! another. In the app hue is pitch, red for deep and violet for high. Here the scale is closed to a
//! ring: from the red of the deepest voice past the violet of the highest down to blue and teal.
//!
//! `cargo run --release -p voice-changer --example app-icon` writes `macos/AppIcon.icns` and
//! `windows/app.ico`. With a folder as argument it also puts every size there as a PNG, and a sheet that
//! shows them on light and dark ground.

use image::{RgbaImage, imageops};
use std::{error::Error, fs, path::Path, process::Command};
use vc_ui::{
    prelude::*,
    testing::Harness,
    voice::{Look, Pose, Traits, VoiceArt, look},
};

/// How many hues are drawn. Between two neighbours the hue moves so little that mixing them leaves no
/// grey.
const HUES: usize = 17;

/// One way to draw it. Small icons need a larger form with fewer folds.
struct Cut {
    /// Of the form, as a part of the tile's width.
    radius: f32,
    /// How close the folds are, and how deep.
    folds: (f32, f32),
}
const LARGE: Cut = Cut { radius: 0.375, folds: (23.0, 0.055) };
const MIDDLE: Cut = Cut { radius: 0.40, folds: (19.0, 0.068) };
const SMALL: Cut = Cut { radius: 0.435, folds: (15.0, 0.085) };
/// Across the folds, from the lit side to the dark one, in degrees. Red goes on after 360.
const FROM: f32 = 388.0;
const TO: f32 = 182.0;

struct Tile<'a> {
    art: VoiceArt,
    look: Look,
    cut: &'a Cut,
}

impl App for Tile<'_> {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        let (art, look, radius, size) = (self.art, self.look, self.cut.radius, ui.size);
        ui.add(El::canvas(size.x, size.y, move |p, r| {
            // The form is heavier below, so its middle goes a little higher.
            let at = r.origin() + vec2(r.w * 0.512, r.h * 0.468);
            let pose = Pose { level: 0.18, live: 1.0, slow: 0.9, wave: 1.2, presence: 1.0 };
            // The same ground for every hue: ink, with a little light from the form.
            let ground = Look { room: Lch(0.135, 0.040, 272.0), ..form_at(262.0, (1.0, 0.0)) };
            art.paint_room(p, r, &ground, &pose, at, radius * r.w);
            art.paint_body(p, &look, &pose, at, radius * r.w);
        }));
    }
}

/// The form in one hue. Only the colours differ, so that all of them can be mixed.
fn form_at(hue: f32, folds: (f32, f32)) -> Look {
    let c = 0.185 + 0.02 * ((hue - 290.0) / 60.0).clamp(-1.0, 1.0);
    // Reds need more light than blues to look equally bright.
    let l = 0.62 + 0.03 * ((hue - 300.0) / 90.0).clamp(0.0, 1.0);
    Look {
        gloss: 1.0,
        seed: 1.48,
        body: Lch(l, c, hue),
        light: Lch(0.87, c * 0.72, hue + 24.0),
        deep: Lch(0.33, c * 0.75, hue - 26.0),
        // Width, height, squareness, swell; folds: how close, how deep, crease, twist; lean, tilt; speed
        // of the swell, roughness; two weaker sets of folds, which would show as facets at this size.
        form: [1.04, 0.97, 2.02, 0.19, folds.0, folds.1, 0.6, 1.26, 0.47, -0.37, 1.25, 0.0, 0.0, 0.0],
        ..look(&Traits { hz: 210.0, breath: 0.05, grit: 0.0, bright: 0.85 }, 25, 0.0)
    }
}

fn linear(v: u8) -> f32 {
    vc_ui::color::decode(v as f32 / 255.0)
}
fn byte(v: f32) -> u8 {
    (vc_ui::color::encode(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8
}

struct Studio {
    window: Harness,
    art: VoiceArt,
}

impl Studio {
    fn new() -> Result<Self, Box<dyn Error>> {
        let mut gpu = Gpu::headless()?;
        let art = VoiceArt::new(&mut gpu);
        Ok(Self { window: Harness::new(gpu, 64.0, 64.0, 1.0), art })
    }

    fn picture(&mut self, size: u32, look: Look, cut: &Cut) -> Result<RgbaImage, Box<dyn Error>> {
        self.window.ui.size = vec2(size as f32, size as f32);
        let mut tile = Tile { art: self.art, look, cut };
        self.window.frame(&mut tile);
        self.window.frame(&mut tile);
        Ok(self.window.capture()?)
    }

    /// The square tile, `size` pixels wide, with rounded corners. `corner` is a part of the width.
    fn tile(&mut self, size: u32, corner: f32) -> Result<RgbaImage, Box<dyn Error>> {
        let cut = match size {
            0..=40 => &SMALL,
            41..=100 => &MIDDLE,
            _ => &LARGE,
        };
        // Drawn larger and scaled down, which is what smooths the edges.
        let large = size * if size >= 512 { 2 } else { 4 };
        let hue = |i: usize| FROM + (TO - FROM) * i as f32 / (HUES - 1) as f32;
        let strips = (0..HUES).map(|i| self.picture(large, form_at(hue(i), cut.folds), cut)).collect::<Result<Vec<_>, _>>()?;
        let shape = rounded(large, corner);
        // A line of light on the upper edge, one pixel of the finished icon wide. In a small icon that
        // would be a bar, so it fades.
        let strength = 0.10 * (size as f32 / 400.0).min(1.0);
        let step = large / size;
        let edge = |x: u32, y: u32| shape(x, y) - y.checked_sub(step).map_or(0.0, |y| shape(x, y));
        let mixed = RgbaImage::from_fn(large, large, |x, y| {
            let (u, v) = (x as f32 / large as f32 - 0.5, y as f32 / large as f32 - 0.5);
            // Every fold gets its own hue.
            let t = (0.5 + (u * 0.500 + v * 0.866) / (2.0 * cut.radius)).clamp(0.0, 0.9999) * (HUES - 1) as f32;
            let (i, k) = (t as usize, t.fract());
            let (a, b) = (strips[i].get_pixel(x, y), strips[i + 1].get_pixel(x, y));
            let shine = strength * edge(x, y).max(0.0);
            let c = [0, 1, 2].map(|n| byte(linear(a[n]) * (1.0 - k) + linear(b[n]) * k + shine));
            image::Rgba([c[0], c[1], c[2], (shape(x, y) * 255.0) as u8])
        });
        Ok(shrink(&mixed, size))
    }

    /// On the grid of macOS: the tile covers 824 of 1024 parts and throws a soft shadow.
    fn mac(&mut self, size: u32) -> Result<RgbaImage, Box<dyn Error>> {
        let part = |n: f32| (n / 1024.0 * size as f32).round() as u32;
        let tile = self.tile(part(824.0), 185.4 / 824.0)?;
        let left = (size - tile.width()) / 2;
        let mut shape = RgbaImage::new(size, size);
        for (x, y, p) in tile.enumerate_pixels() {
            let below = (y + left + part(12.0)).min(size - 1);
            shape.put_pixel(x + left, below, image::Rgba([0, 0, 0, (p[3] as f32 * 0.38) as u8]));
        }
        let mut icon = if size >= 64 { imageops::blur(&shape, size as f32 * 0.0137) } else { RgbaImage::new(size, size) };
        imageops::overlay(&mut icon, &tile, left as i64, left as i64);
        Ok(icon)
    }

    /// Windows leaves the shape to the icon and draws no margin of its own.
    fn windows(&mut self, size: u32) -> Result<RgbaImage, Box<dyn Error>> {
        let margin = if size >= 48 { size / 24 } else { 0 };
        let tile = self.tile(size - 2 * margin, 0.215)?;
        let mut icon = RgbaImage::new(size, size);
        imageops::overlay(&mut icon, &tile, margin as i64, margin as i64);
        Ok(icon)
    }
}

/// The outline of icons on a Mac: a corner that begins to bend before the circle does. The numbers are
/// Apple's, as found in the paths that its own function makes. Gives 1 inside and 0 outside.
fn rounded(size: u32, corner: f32) -> impl Fn(u32, u32) -> f32 {
    let r = corner * size as f32;
    const START: f32 = 1.528_665;
    const CURVES: [[(f32, f32); 4]; 3] = [
        [(START, 0.0), (1.088_493, 0.0), (0.868_407, 0.0), (0.631_494, 0.074_911)],
        [(0.631_494, 0.074_911), (0.372_824, 0.169_060), (0.169_060, 0.372_824), (0.074_911, 0.631_494)],
        [(0.074_911, 0.631_494), (0.0, 0.868_407), (0.0, 1.088_493), (0.0, START)],
    ];
    // How far the edge is from the side, in the middle of every row of pixels.
    let mut inset: Vec<f32> = Vec::new();
    for c in CURVES {
        for i in 0..=2000 {
            let t = i as f32 / 2000.0;
            let mix = |f: fn((f32, f32)) -> f32| {
                let (a, b, u) = (c.map(f), [1.0, 3.0, 3.0, 1.0], 1.0 - t);
                (0..4).map(|k| a[k] * b[k] * u.powi(3 - k as i32) * t.powi(k as i32)).sum::<f32>()
            };
            let (x, y) = (mix(|p| p.0) * r, mix(|p| p.1) * r);
            if y >= inset.len() as f32 + 0.5 {
                inset.push(x);
            }
        }
    }
    move |x, y| {
        let near = |v: u32| v.min(size - 1 - v);
        let (x, y) = (near(x), near(y));
        let out = inset.get(y as usize).copied().unwrap_or(0.0);
        f32::from(x as f32 + 0.5 >= out)
    }
}

/// The mean of whole blocks of pixels, in linear light, so that thin highlights keep their strength.
fn shrink(from: &RgbaImage, size: u32) -> RgbaImage {
    let n = from.width() / size;
    RgbaImage::from_fn(size, size, |x, y| {
        let mut sum = [0.0f32; 4];
        for (dx, dy) in (0..n * n).map(|i| (i % n, i / n)) {
            let p = from.get_pixel(x * n + dx, y * n + dy);
            let a = p[3] as f32 / 255.0;
            (0..3).for_each(|i| sum[i] += linear(p[i]) * a);
            sum[3] += a;
        }
        let a = sum[3].max(1e-6);
        image::Rgba([byte(sum[0] / a), byte(sum[1] / a), byte(sum[2] / a), (sum[3] / (n * n) as f32 * 255.0 + 0.5) as u8])
    })
}

/// An icon file for Windows: small pictures as plain bitmaps, which every tool reads, large ones as PNG.
fn ico(pictures: &[RgbaImage]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut data: Vec<Vec<u8>> = Vec::new();
    for p in pictures {
        let (w, h) = p.dimensions();
        if w >= 256 {
            let mut png = std::io::Cursor::new(Vec::new());
            p.write_to(&mut png, image::ImageFormat::Png)?;
            data.push(png.into_inner());
            continue;
        }
        // BITMAPINFOHEADER, twice as high as the picture because an unused mask follows it.
        let mut b: Vec<u8> = [40, w, h * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
        for y in (0..h).rev() {
            b.extend((0..w).map(|x| p.get_pixel(x, y).0).flat_map(|[r, g, b, a]| [b, g, r, a]));
        }
        b.resize(b.len() + (w.div_ceil(32) * 4 * h) as usize, 0);
        data.push(b);
    }
    let mut out: Vec<u8> = [0u16, 1, data.len() as u16].iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut at = 6 + 16 * data.len();
    for (p, d) in pictures.iter().zip(&data) {
        let side = p.width() as u8; // 256 is written as 0
        out.extend([side, side, 0, 0, 1, 0, 32, 0]);
        out.extend((d.len() as u32).to_le_bytes());
        out.extend((at as u32).to_le_bytes());
        at += d.len();
    }
    out.extend(data.concat());
    Ok(out)
}

fn main() -> Result<(), Box<dyn Error>> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging");
    let look_at = std::env::args().nth(1).map(std::path::PathBuf::from);
    let mut studio = Studio::new()?;

    let set = std::env::temp_dir().join(format!("app-icon-{}.iconset", std::process::id()));
    fs::create_dir_all(&set)?;
    let mut shown: Vec<RgbaImage> = Vec::new();
    for points in [16u32, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let icon = studio.mac(points * scale)?;
            let name = if scale == 2 { format!("icon_{points}x{points}@2x.png") } else { format!("icon_{points}x{points}.png") };
            icon.save(set.join(&name))?;
            if let Some(dir) = &look_at {
                fs::create_dir_all(dir)?;
                icon.save(dir.join(format!("mac-{name}")))?;
            }
            if points * scale != 1024 && !shown.iter().any(|s| s.width() == icon.width()) {
                shown.push(icon);
            }
        }
    }
    if cfg!(target_os = "macos") {
        let done = Command::new("iconutil").args(["-c", "icns", "-o"]).arg(here.join("macos/AppIcon.icns")).arg(&set).status()?;
        assert!(done.success(), "iconutil");
    }
    for e in fs::read_dir(&set)? {
        fs::remove_file(e?.path())?;
    }
    fs::remove_dir(&set)?;

    let windows = [16, 20, 24, 32, 40, 48, 64, 128, 256].map(|s| studio.windows(s)).into_iter().collect::<Result<Vec<_>, _>>()?;
    fs::write(here.join("windows/app.ico"), ico(&windows)?)?;

    if let Some(dir) = &look_at {
        for w in &windows {
            w.save(dir.join(format!("windows-{}.png", w.width())))?;
        }
        sheet(&[&shown, &windows]).save(dir.join("sheet.png"))?;
    }
    Ok(())
}

/// Every size side by side, on light and on dark ground.
fn sheet(rows: &[&[RgbaImage]]) -> RgbaImage {
    let width = rows.iter().map(|r| r.iter().map(|i| i.width() + 24).sum::<u32>()).max().unwrap_or(0) + 24;
    let high = |r: &[RgbaImage]| r.iter().map(|i| i.height()).max().unwrap_or(0) + 48;
    let mut out = RgbaImage::new(width, rows.iter().map(|r| high(r) * 2).sum());
    let mut y = 0;
    for r in rows {
        for ground in [[236, 236, 240, 255], [30, 32, 36, 255]] {
            let mut x = 24;
            for (px, py) in (0..width).flat_map(|px| (y..y + high(r)).map(move |py| (px, py))) {
                out.put_pixel(px, py, image::Rgba(ground));
            }
            for i in *r {
                imageops::overlay(&mut out, i, x as i64, (y + (high(r) - i.height()) / 2) as i64);
                x += i.width() + 24;
            }
            y += high(r);
        }
    }
    out
}
