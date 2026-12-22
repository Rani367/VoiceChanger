//! Renders every voice's portrait and a few bodies to PNG files, for judging the shaders.
//! `cargo run -p vc-ui --example forms -- <folder>`
#[path = "demo/voices.rs"]
mod voices;
use vc_ui::{
    prelude::*,
    render::{Gpu, Renderer},
    scene::Scene,
    text::TextSystem,
    voice::{Blob, Pose, VoiceArt, look},
};
use voices::VOICES;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&dir)?;
    let mut gpu = Gpu::headless()?;
    let art = VoiceArt::new(&mut gpu);
    let mut r = Renderer::new(gpu);
    let (mut scene, mut text) = (Scene::default(), TextSystem::new(false));
    let looks: Vec<_> = VOICES.iter().enumerate().map(|(i, v)| look(&v.traits, i as u32, 0.0)).collect();
    let (w, h) = (140.0, 165.0);

    scene.begin(((w + 10.0) * 10.0 + 10.0) as u32 * 2 / 2, ((h + 10.0) * 4.0 + 10.0) as u32, 1.0);
    let mut p = Painter::new(&mut scene, &mut text);
    p.quad(Quad::new(rect(0.0, 0.0, 4000.0, 4000.0), Color::lch(0.14, 0.01, 250.0)));
    for (i, l) in looks.iter().enumerate() {
        let at = rect(10.0 + (i % 10) as f32 * (w + 10.0), 10.0 + (i / 10) as f32 * (h + 10.0), w, h);
        art.paint_card(&mut p, at, 18.0.into(), l, i as u32, &Pose::default());
        p.text(VOICES[i].name, &type_::NAME, vec2(at.x + 12.0, at.bottom() - 42.0), WHITE);
        p.text(VOICES[i].manner, &type_::SMALL, vec2(at.x + 12.0, at.bottom() - 23.0), WHITE.alpha(0.8));
    }
    r.capture(&mut scene, &mut text, 0.0)?.save(dir.join("cards.png"))?;

    scene.begin(1500, 1000, 1.0);
    let mut p = Painter::new(&mut scene, &mut text);
    for (n, i) in [1usize, 5, 9, 12, 15, 18, 21, 26, 30, 32, 37, 39].into_iter().enumerate() {
        let cell = rect((n % 4) as f32 * 375.0, (n / 4) as f32 * 333.0, 375.0, 333.0);
        let pose = Pose { level: 0.0, live: 1.0, slow: 3.0, wave: 0.0, presence: 1.0 };
        art.paint_room(&mut p, cell, &looks[i], &pose, cell.center(), 125.0);
        art.paint_body(&mut p, &looks[i], &pose, cell.center(), 125.0);
        p.text(VOICES[i].name, &type_::NAME, cell.origin() + vec2(12.0, 8.0), WHITE);
        p.text(VOICES[i].line, &type_::SMALL, cell.origin() + vec2(12.0, 306.0), WHITE.alpha(0.8));
    }
    r.capture(&mut scene, &mut text, 0.0)?.save(dir.join("bodies.png"))?;

    // Two voices come closer to a third until they are one.
    scene.begin(2400, 1600, 2.0);
    let mut p = Painter::new(&mut scene, &mut text);
    for (n, far) in [185.0, 150.0, 132.0, 112.0, 85.0, 40.0].into_iter().enumerate() {
        let cell = rect((n % 3) as f32 * 400.0, (n / 3) as f32 * 400.0, 400.0, 400.0);
        let (c, pose) = (cell.center(), Pose { live: 0.6, slow: 3.0, presence: 1.0, ..Default::default() });
        art.paint_room(&mut p, cell, &looks[18], &pose, c, 80.0);
        let blob = |i: usize, center, radius| Blob { look: looks[i], pose, center, radius };
        let near = [blob(18, c, 80.0), blob(3, c + vec2(-0.82, -0.5) * far, 42.0), blob(33, c + vec2(0.7, 0.75) * far, 34.0)];
        art.paint_flow(&mut p, &near, 40.0);
    }
    r.capture(&mut scene, &mut text, 0.0)?.save(dir.join("flow.png"))?;
    println!("GPU ms: {:?}", r.gpu_times);
    Ok(())
}
