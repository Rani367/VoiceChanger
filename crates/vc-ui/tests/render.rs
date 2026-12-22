//! Pictures drawn without a window, so they work with the display locked and in CI.
use vc_ui::{
    color::{Color, WHITE},
    geom::{Affine, rect, vec2},
    icon,
    render::{Gpu, Renderer, shader_sources},
    scene::{Fill, Glass, Painter, Quad, Scene, Shadow},
    text::{TextStyle, TextSystem},
};

fn out(name: &str) -> std::path::PathBuf {
    let dir = std::env::var("VC_UI_SHOTS").unwrap_or_else(|_| env!("CARGO_TARGET_TMPDIR").into());
    std::fs::create_dir_all(&dir).unwrap();
    std::path::Path::new(&dir).join(name)
}

fn draw(name: &str, w: u32, h: u32, scale: f32, f: impl FnOnce(&mut Painter)) -> image::RgbaImage {
    let mut r = Renderer::new(Gpu::headless().expect("a GPU"));
    let (mut scene, mut text) = (Scene::default(), TextSystem::new(false));
    scene.begin(w, h, scale);
    f(&mut Painter::new(&mut scene, &mut text));
    let image = r.capture(&mut scene, &mut text, 0.0).unwrap();
    image.save(out(name)).unwrap();
    image
}

#[test]
fn shapes() {
    let c = |h| Color::lch(0.68, 0.16, h);
    let img = draw("shapes.png", 1200, 760, 2.0, |p| {
        p.quad(Quad::new(
            rect(0.0, 0.0, 600.0, 380.0),
            Fill::vertical(Color::lch(0.30, 0.06, 250.0), Color::lch(0.16, 0.03, 280.0)),
        ));
        for (i, r) in [0.0, 8.0, 20.0, 34.0].into_iter().enumerate() {
            let q = rect(20.0 + i as f32 * 90.0, 20.0, 70.0, 70.0);
            p.shadow(q, r.into(), Shadow::new(vc_ui::color::BLACK.alpha(0.5), 9.0, 6.0));
            p.quad(
                Quad::new(q, Fill::vertical(c(40.0 + 60.0 * i as f32), c(80.0 + 60.0 * i as f32)))
                    .radius(r)
                    .border(1.0, WHITE.alpha(0.35)),
            );
        }
        p.with_transform(Affine::rotate(0.35).around(vec2(430.0, 55.0)), |p| {
            p.quad(Quad::new(rect(395.0, 20.0, 70.0, 70.0), c(320.0)).radius(20.0));
            p.text("tilt", &TextStyle::new(20.0).weight(700.0), vec2(412.0, 42.0), WHITE);
        });
        p.quad(
            Quad::new(rect(490.0, 20.0, 90.0, 70.0), Fill::Radial(vec2(0.3, 0.3), 80.0, c(60.0), c(330.0)))
                .radius(16.0),
        );
        let mut y = 110.0;
        for (s, st) in [
            ("Anselm Vesper", TextStyle::new(54.0).weight(720.0).width(82.0).tracking(-1.0).line_height(1.0)),
            ("Reads the small print aloud and makes it clear.", TextStyle::new(14.5)),
            ("Hamburgefonstiv 0123456789 AVATAR To. fi fl", TextStyle::new(13.0).weight(600.0)),
            ("Small captions stay readable at 11.5 and twelve", TextStyle::new(12.0).weight(450.0)),
        ] {
            y += p.text(s, &st, vec2(20.0, y), WHITE).y + 4.0;
        }
        for (i, icon) in [
            icon::STOP,
            icon::PLAY,
            icon::HEADPHONES,
            icon::SLIDERS,
            icon::MIC,
            icon::MIC_OFF,
            icon::SEARCH,
            icon::HEART,
            icon::HEART_FILLED,
            icon::UPLOAD,
            icon::POWER,
            icon::VOLUME,
            icon::RESET,
            icon::WARNING,
            icon::FILE_AUDIO,
            icon::KEYBOARD,
            icon::CHECK,
            icon::WIN_RESTORE,
        ]
        .into_iter()
        .enumerate()
        {
            p.icon(icon, vec2(32.0 + i as f32 * 30.0, 250.0), 18.0, 2.0, WHITE);
        }
        for i in 0..12 {
            p.quad(Quad::new(rect(20.0 + i as f32 * 30.0, 285.0, 15.0, 80.0), c(i as f32 * 30.0)));
        }
        p.with_clip(rect(400.0, 110.0, 180.0, 110.0), 18.0.into(), [30.0, 0.0, 30.0, 0.0], |p| {
            p.quad(Quad::new(rect(400.0, 110.0, 180.0, 110.0), c(150.0)));
        });
        p.shadow(rect(60.0, 270.0, 240.0, 90.0), 24.0.into(), Shadow::new(vc_ui::color::BLACK.alpha(0.4), 16.0, 10.0));
        p.glass(rect(60.0, 270.0, 240.0, 90.0), 24.0.into(), Glass { blur: 8.0, ..Default::default() });
        p.text("Frosted", &TextStyle::new(18.0).weight(650.0), vec2(84.0, 303.0), WHITE);
        p.layer(rect(330.0, 270.0, 250.0, 90.0), 0.7, 3.0, |p| {
            p.quad(Quad::new(rect(330.0, 270.0, 250.0, 90.0), c(20.0)).radius(20.0));
            p.text("Blurred layer", &TextStyle::new(22.0).weight(650.0), vec2(350.0, 300.0), WHITE);
        });
    });
    // The corner of a radius-34 square is empty, its middle is not.
    let (at, mid) = (img.get_pixel(2 * 291, 2 * 21), img.get_pixel(2 * 325, 2 * 55));
    assert!(at.0[1] < 90 && mid.0[1] > 90, "{at:?} {mid:?}");
}

#[test]
fn shaders_are_valid() {
    assert_eq!(shader_sources(&[]).len(), 2);
}

/// Bodies that come close grow a neck; apart they are the same pictures as alone.
#[test]
fn bodies_flow_into_each_other() {
    use vc_ui::voice::{Blob, Pose, Traits, VoiceArt, look};
    let mut gpu = Gpu::headless().expect("a GPU");
    let art = VoiceArt::new(&mut gpu);
    let mut r = Renderer::new(gpu);
    let (mut scene, mut text) = (Scene::default(), TextSystem::new(false));
    let blob = |hz: f32, x: f32| Blob {
        look: look(&Traits { hz, breath: 0.0, grit: 0.0, bright: 0.6 }, 3, 0.0),
        pose: Pose { presence: 1.0, ..Default::default() },
        center: vec2(x, 100.0),
        radius: 40.0,
    };
    let mut draw = |name: &str, gap: f32, pull: f32| {
        scene.begin(400, 200, 1.0);
        let (a, b) = (blob(90.0, 200.0 - 40.0 - gap * 0.5), blob(240.0, 200.0 + 40.0 + gap * 0.5));
        art.paint_flow(&mut Painter::new(&mut scene, &mut text), &[a, b], pull);
        let image = r.capture(&mut scene, &mut text, 0.0).unwrap();
        image.save(out(name)).unwrap();
        image
    };
    let light = |i: &image::RgbaImage, x: u32| i.get_pixel(x, 100).0[..3].iter().map(|v| *v as u32).sum::<u32>();
    let apart = draw("flow-apart.png", 90.0, 24.0);
    let near = draw("flow-near.png", 8.0, 30.0);
    assert!(light(&apart, 200) < 12 && light(&near, 200) > 90, "{} {}", light(&apart, 200), light(&near, 200));
    // Red on the one side, blue on the other, and something of both in between.
    let [left, middle, right] = [150, 200, 250].map(|x| near.get_pixel(x, 100).0);
    assert!(left[0] > left[2] && right[2] > right[0], "{left:?} {middle:?} {right:?}");
    // With one far away the other is as if alone.
    let alone = draw("flow-alone.png", 200.0, 24.0);
    let worst = (60..140).flat_map(|y| (0..40).map(move |dx| (dx, y))).map(|(dx, y)| {
        let (a, b) = (apart.get_pixel(115 + dx, y).0, alone.get_pixel(60 + dx, y).0);
        a.iter().zip(b).map(|(p, q)| p.abs_diff(q)).max().unwrap_or(0)
    });
    let worst = worst.max().unwrap_or(0);
    assert!(worst <= 8, "a body looks the same wherever it is, but {worst}");
}
