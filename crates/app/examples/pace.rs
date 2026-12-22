//! How long one picture takes, for everything that moves, with 200 voices at Retina size.
//! `cargo run --release -p voice-changer --example pace -- [width height]`
//!
//! `make` is describing, laying out and painting the interface, `draw` handing it to the GPU, `gpu`
//! the GPU's own time, measured one picture at a time. On a busy machine only p10 says much. At 120 pictures a second there are 8.3 ms.

use std::time::Instant;
use vc_core::{Command, store::Scratch, testing::speech};
use vc_ui::{geom::vec2, input::Event, motion::ScrollPhase, render::Output};
use voice_changer::{
    screens::Place,
    testing::{Bench, Plugged, ShowStudio, noises},
};

type Act = fn(&mut Bench, usize);

const PARTS: &[(&str, Act)] = &[
    ("at rest", |_, _| {}),
    ("scrolling", |b, i| {
        b.h.move_to(800.0, 400.0);
        b.h.event(Event::Scroll(vec2(0.0, if i % 240 < 180 { 40.0 } else { -90.0 }), ScrollPhase::Move));
    }),
    ("over the cards", |b, i| b.h.move_to(480.0 + (i * 5 % 640) as f32, 250.0 + (i * 3 % 400) as f32)),
    ("choosing", |b, i| {
        if i % 45 == 0 {
            let s = b.state();
            let card = s.library.shown[(i / 45 * 7 + 3) % 200].clone();
            b.send(Command::Choose(card))
        }
    }),
    ("sound panel", |b, i| {
        if i % 60 == 0 {
            b.shell.view.sound.open = !b.shell.view.sound.open
        }
    }),
    ("filtering", |b, i| {
        if i % 60 == 0 {
            let height = [None, Some(vc_core::library::Height::High)][i / 60 % 2];
            b.send(Command::Search(vc_core::library::Query { height, ..Default::default() }))
        }
    }),
    ("places", |b, i| {
        if i % 70 == 0 {
            b.shell.view.go(Place::ALL[i / 70 % 5])
        }
    }),
    ("speaking", |b, i| {
        if i == 0 {
            b.shell.view.go(Place::Voices);
            b.say(speech(150.0, 60.0, 0.4, 3));
            b.send(Command::Power(true));
        }
    }),
    ("as myself", |b, i| {
        if i == 0 {
            b.send(Command::SpeakAsMe(true))
        }
    }),
    ("blending", |b, i| {
        if i == 0 {
            b.send(Command::SpeakAsMe(false));
            b.send(Command::Power(false));
            b.shell.view.go(Place::Mine);
            b.run(1.0);
            b.click("Blend voices");
            b.run(1.0);
            ["Osgood", "Bram", "Thane", "Bram 3"].iter().for_each(|v| b.click(v));
            b.run(1.0);
            let p = b.h.rect("Bram on the table").center();
            b.press_at(p);
        }
        // Round and in and out, so that everything flows all the time.
        let c = b.shell.view.mine.blend.forms().next().expect("a table").center();
        let (a, d) = (i as f32 * 0.02, 120.0 + 70.0 * (i as f32 * 0.05).sin());
        b.h.move_to(c.x + a.cos() * d, c.y + a.sin() * d);
    }),
    ("a take plays", |b, i| {
        if i == 0 {
            b.release();
            b.shell.view.go(Place::Studio);
            let dir = Scratch::new("pace");
            b.send(Command::AddTake(noises::talk(dir.path(), "Talk", 140.0, 20.0, 3)));
            b.run(0.1);
            b.until("opened", |s| s.takes.len() == 1 && s.opening == 0);
            b.run(1.0);
            b.click("Play");
        }
    }),
    ("sixty sounds", |b, i| {
        if i == 0 {
            b.shell.view.go(Place::Soundboard);
            let dir = Scratch::new("pace");
            let files = noises::write(dir.path(), 12);
            (0..60).for_each(|i| b.send(Command::AddPad(files[i % 12].clone())));
            b.until("added", |s| s.board.pads.len() == 60);
            b.run(1.0);
        }
        // Ten of them all the time.
        if i % 60 < 10 {
            let id = b.state().board.pads[(i % 60) * 3].id;
            b.send(Command::PlayPad(id))
        }
        b.h.move_to(500.0, 400.0);
        b.h.event(Event::Scroll(vec2(0.0, if i % 240 < 120 { 12.0 } else { -12.0 }), ScrollPhase::Move));
    }),
    ("settings", |b, i| {
        if i == 0 {
            b.send(Command::StopSounds);
            b.shell.view.go(Place::Settings);
            b.run(1.0);
        }
        b.h.move_to(700.0, 400.0);
        b.h.event(Event::Scroll(vec2(0.0, if i % 240 < 120 { 25.0 } else { -25.0 }), ScrollPhase::Move));
    }),
];

/// The first start: the pearl listens, falls apart, and the voices speak.
const WELCOME: &[(&str, Act)] = &[
    ("reading", |b, i| {
        if i == 0 {
            b.click("Read a line");
            b.run(0.5);
            b.say(speech(140.0, 6.0, 0.4, 1));
        }
    }),
    ("falling apart", |b, i| {
        if i == 0 {
            b.until("read", |s| s.takes.first().is_some_and(|t| t.versions.len() == 6));
        }
    }),
    ("six voices", |b, i| {
        if i % 90 == 0 {
            b.key(if i % 180 == 0 { vc_ui::input::NamedKey::ArrowRight } else { vc_ui::input::NamedKey::ArrowLeft })
        }
    }),
];

fn at(v: &mut [f32], q: f32) -> f32 {
    v.sort_by(f32::total_cmp);
    v[((v.len() - 1) as f32 * q) as usize]
}

fn main() {
    let all = Plugged { mic: true, virtual_mic: true, phones: true };
    let size: Vec<f32> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let (w, h) = if let [w, h, ..] = size[..] { (w, h) } else { (1180.0, 760.0) };
    let mut b = Bench::with(w, h, 2.0, 200, all);
    b.send(Command::Choose(b.voice("Saoirse")));
    b.run(1.5);
    println!("{:<16} {:>20} {:>20} {:>20}   shapes", "", "make p10  50  99", "draw p10  50  99", "gpu p10  50  99");
    measure(&mut b, PARTS);
    println!("{} portraits, {} MB of targets", b.shell.portraits(), b.h.gfx.target_bytes() / 1_000_000);
    measure(&mut Bench::first(w, h, 2.0, ShowStudio::new(40), all), WELCOME);
}

fn measure(b: &mut Bench, parts: &[(&str, Act)]) {
    let out = b.h.gfx.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: (2.0 * b.h.ui.size.x) as u32, height: (2.0 * b.h.ui.size.y) as u32, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (name, act) in parts {
        let (mut make, mut draw, mut shapes) = (vec![], vec![], 0);
        b.h.gfx.gpu_times.clear();
        for i in 0..360 {
            act(b, i);
            b.core_step();
            let t = Instant::now();
            b.h.frame(&mut b.shell);
            make.push(t.elapsed().as_secs_f32() * 1e3);
            let t = Instant::now();
            let time = b.h.time as f32;
            b.h.gfx.render(&mut b.h.scene, b.h.ui.text_mut(), time, &out, Output::DisplayP3);
            draw.push(t.elapsed().as_secs_f32() * 1e3);
            b.h.gfx.wait();
            shapes = shapes.max(b.h.scene.stats().0);
        }
        let mut gpu = b.h.gfx.gpu_times.clone();
        let two = |v: &mut Vec<f32>| if v.is_empty() { "-".into() } else { format!("{:.2}  {:.2}  {:.2}", at(v, 0.1), at(v, 0.5), at(v, 0.99)) };
        println!("{name:<16} {:>20} {:>20} {:>20}   {shapes}", two(&mut make), two(&mut draw), two(&mut gpu));
    }
}
