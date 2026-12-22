//! Pictures of the gallery at several states and sizes, drawn without a window.
//! `cargo run -p vc-ui --example shots -- <folder> [name...]`
mod demo;
use demo::Demo;
use std::path::Path;
use vc_ui::{
    geom::vec2,
    input::{Button, Event, NamedKey},
    render::Gpu,
    testing::Harness,
    voice::VoiceArt,
};

type Shot = (&'static str, (f32, f32, f32), fn(&mut Harness, &mut Demo));

const SHOTS: &[Shot] = &[
    ("main", (1240.0, 800.0, 2.0), |_, _| {}),
    ("hover", (1240.0, 800.0, 2.0), |h, d| {
        h.move_to(700.0, 330.0);
        h.run(d, 0.8);
    }),
    ("panel", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Shape");
        h.run(d, 0.8);
        let r = h.rect("Breath");
        h.drag(d, r.center(), r.center() + vec2(60.0, 0.0));
        h.run(d, 0.5);
    }),
    ("panel-mid", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Shape");
        h.run(d, 0.16);
    }),
    ("violet", (1240.0, 800.0, 2.0), |h, d| {
        d.select(37, &h.ui);
        h.key(d, NamedKey::Tab);
        for _ in 0..12 {
            if h.ui
                .focused()
                .is_some_and(|f| h.ui.rect(f).w > 100.0 && h.ui.rect(f).x > 460.0 && h.ui.rect(f).h > 120.0)
            {
                break;
            }
            h.key(d, NamedKey::Tab);
        }
        h.key(d, NamedKey::ArrowRight);
        h.key(d, NamedKey::ArrowLeft);
        h.run(d, 1.2);
    }),
    ("change-mid", (1240.0, 800.0, 2.0), |h, d| {
        d.select(21, &h.ui);
        h.run(d, 0.15);
    }),
    ("live", (1240.0, 800.0, 2.0), |h, d| {
        d.select(18, &h.ui);
        d.live = true;
        h.run(d, 2.35);
    }),
    ("filter-mid", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "High");
        h.run(d, 0.16);
    }),
    ("search", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Search voices");
        h.type_text(d, "br");
        h.run(d, 0.8);
    }),
    ("nothing", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Search voices");
        h.type_text(d, "zzz");
        h.run(d, 0.8);
    }),
    ("studio", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Studio and settings");
        h.run(d, 1.2);
        let r = h.rect("Take");
        h.drag(d, vec2(r.x + r.w * 0.42, r.center().y), vec2(r.x + r.w * 0.78, r.center().y));
        h.click(d, "Input");
        h.run(d, 0.6);
    }),
    ("studio-toasts", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Studio and settings");
        h.run(d, 1.2);
        h.click(d, "Say something");
        h.run(d, 0.3);
        let r = h.rect("Take");
        h.drag(d, vec2(r.x + r.w * 0.42, r.center().y), vec2(r.x + r.w * 0.78, r.center().y));
        h.click(d, "Trim to selection");
        h.event(Event::FilesOver(vec!["take.wav".into()]));
        let r = h.rect("Drop a recording here. or click to choose one");
        h.move_to(r.center().x, r.center().y);
        h.run(d, 0.6);
    }),
    ("sheet", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Studio and settings");
        h.run(d, 1.2);
        h.click(d, "Remove all");
        h.run(d, 0.9);
    }),
    ("page-mid", (1240.0, 800.0, 2.0), |h, d| {
        h.click(d, "Studio and settings");
        h.run(d, 0.18);
    }),
    ("tooltip", (1240.0, 800.0, 2.0), |h, d| {
        let r = h.rect("Studio and settings");
        h.move_to(r.center().x, r.center().y);
        h.run(d, 1.0);
    }),
    ("scale1", (1240.0, 800.0, 1.0), |_, _| {}),
    ("scale15", (1100.0, 720.0, 1.5), |h, d| {
        d.select(33, &h.ui);
        d.panel = true;
        h.run(d, 1.0);
    }),
    ("small", (820.0, 560.0, 2.0), |h, d| {
        d.select(4, &h.ui);
        h.run(d, 1.0);
    }),
    ("large", (1800.0, 1100.0, 1.0), |h, d| {
        d.select(26, &h.ui);
        d.panel = true;
        h.run(d, 1.0);
    }),
    ("bottom", (1240.0, 800.0, 2.0), |h, d| {
        h.move_to(700.0, 400.0);
        for _ in 0..30 {
            h.event(Event::Wheel(vec2(0.0, 3.0)));
            h.frame(d);
        }
        h.run(d, 1.0);
        h.event(Event::Down(Button::Secondary));
        h.frame(d);
    }),
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| ".".into());
    let only: Vec<String> = args.collect();
    std::fs::create_dir_all(&dir)?;
    for (name, (w, h, scale), act) in SHOTS {
        if !only.is_empty() && !only.iter().any(|o| o == name) {
            continue;
        }
        let mut gpu = Gpu::headless()?;
        let art = VoiceArt::new(&mut gpu);
        let mut harness = Harness::new(gpu, *w, *h, *scale);
        let mut demo = Demo::new(art);
        harness.run(&mut demo, 1.2);
        act(&mut harness, &mut demo);
        harness.capture()?.save(Path::new(&dir).join(format!("{name}.png")))?;
        println!("{name}: {:?} instances and draws", harness.scene.stats());
    }
    Ok(())
}
