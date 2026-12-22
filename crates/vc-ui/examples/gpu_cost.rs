//! GPU milliseconds per frame of the gallery, one frame at a time so that nothing overlaps.
mod demo;
use demo::Demo;
use vc_ui::{
    geom::vec2,
    input::Event,
    motion::ScrollPhase,
    render::{Gpu, Output},
    testing::Harness,
    voice::VoiceArt,
};

type Act = fn(&mut Harness, &mut Demo, usize);

/// What single ingredients cost, each drawn over the whole window.
fn ingredients() -> Result<(), Box<dyn std::error::Error>> {
    use vc_ui::{prelude::*, scene::Scene, text::TextSystem};
    type Paint = fn(&mut Painter);
    let window = rect(0.0, 0.0, 1240.0, 800.0);
    let parts: [(&str, Paint); 6] = [
        ("nothing", |_| {}),
        ("solid", |p| p.quad(Quad::new(rect(0.0, 0.0, 1240.0, 800.0), WHITE.alpha(0.5)))),
        ("10 solids", |p| (0..10).for_each(|_| p.quad(Quad::new(rect(0.0, 0.0, 1240.0, 800.0), WHITE.alpha(0.5))))),
        ("gradient", |p| p.quad(Quad::new(rect(0.0, 0.0, 1240.0, 800.0), Fill::vertical(WHITE, BLACK)).radius(20.0))),
        ("25 shadows", |p| {
            for i in 0..25 {
                let r = rect(480.0 + (i % 5) as f32 * 146.0, 60.0 + (i / 5) as f32 * 168.0, 134.0, 155.0);
                p.shadow(r, 19.0.into(), Shadow::new(BLACK.alpha(0.3), 7.0, 4.0))
            }
        }),
        ("clipped solid", |p| {
            p.with_clip(rect(0.0, 0.0, 1240.0, 800.0), 0.0.into(), [24.0, 0.0, 46.0, 0.0], |p| {
                p.quad(Quad::new(rect(0.0, 0.0, 1240.0, 800.0), WHITE.alpha(0.5)))
            })
        }),
    ];
    let mut r = Renderer::new(Gpu::headless()?);
    let (mut scene, mut text) = (Scene::default(), TextSystem::new(false));
    let out = target(&r, 2480, 1600);
    println!("ingredients over {window:?} at scale 2");
    for (name, paint) in parts {
        r.gpu_times.clear();
        for _ in 0..200 {
            scene.begin(2480, 1600, 2.0);
            paint(&mut Painter::new(&mut scene, &mut text));
            r.render(&mut scene, &mut text, 0.0, &out, Output::DisplayP3);
            r.wait();
        }
        let mut t = r.gpu_times.clone();
        t.sort_by(f32::total_cmp);
        println!("  {name:<16} p10 {:.2}  p50 {:.2} ms", t[t.len() / 10], t[t.len() / 2]);
    }
    Ok(())
}

fn target(r: &vc_ui::render::Renderer, width: u32, height: u32) -> wgpu::Texture {
    r.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    ingredients()?;
    let states: [(&str, Act); 6] = [
        ("without the body", |_, d, _| d.pose.presence = 0.0),
        ("at rest", |_, _, _| {}),
        ("speaking", |_, d, _| d.live = true),
        ("changing voice", |h, d, i| {
            if i.is_multiple_of(60) {
                d.select((d.selected + 11) % 40, &h.ui)
            }
        }),
        ("side panel", |_, d, i| {
            if i.is_multiple_of(60) {
                d.panel = !d.panel
            }
        }),
        ("scrolling", |h, _, i| {
            h.move_to(800.0, 400.0);
            h.event(Event::Scroll(vec2(0.0, if i % 120 < 60 { 14.0 } else { -14.0 }), ScrollPhase::Move));
        }),
    ];
    for (w, h, scale) in [(1240.0, 800.0, 2.0), (1240.0, 800.0, 1.0)] {
        println!("{w} by {h} at scale {scale}");
        for (name, act) in states {
            let mut gpu = Gpu::headless()?;
            let art = VoiceArt::new(&mut gpu);
            let mut harness = Harness::new(gpu, w, h, scale);
            let mut demo = Demo::new(art);
            harness.run(&mut demo, 1.0);
            let out = target(&harness.gfx, (w * scale) as u32, (h * scale) as u32);
            harness.gfx.gpu_times.clear();
            for i in 0..240 {
                act(&mut harness, &mut demo, i);
                harness.frame(&mut demo);
                let time = harness.time as f32;
                harness.gfx.render(&mut harness.scene, harness.ui.text_mut(), time, &out, Output::DisplayP3);
                harness.gfx.wait();
            }
            let mut t = harness.gfx.gpu_times.clone();
            t.sort_by(f32::total_cmp);
            let at = |q: f32| t[((t.len() - 1) as f32 * q) as usize];
            println!(
                "  {name:<16} min {:.2}  p50 {:.2}  p95 {:.2} ms  ({} frames)",
                at(0.0),
                at(0.5),
                at(0.95),
                t.len()
            );
        }
    }
    Ok(())
}
