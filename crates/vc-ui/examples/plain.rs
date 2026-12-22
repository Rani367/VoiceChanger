//! How often a nearly empty window can be drawn on a display: the ceiling for everything else.
use vc_ui::{app, app::FrameInfo, prelude::*};
struct Plain(Vec<FrameInfo>, std::time::Instant);
impl App for Plain {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        let x = (ui.time as f32 * 3.0).sin() * 100.0 + 120.0;
        ui.add(El::row().at(x, 60.0).size(40.0, 40.0).bg(WHITE).radius(10.0));
        ui.animate();
        if self.1.elapsed().as_secs_f32() > 2.5 {
            let mut w: Vec<f32> = self.0.iter().map(|f| f.wait).collect();
            w.sort_by(f32::total_cmp);
            println!(
                "{} frames in 2.5 s, refresh {:.2} ms, wait p50 {:.2}",
                w.len(),
                self.0[9].refresh,
                w[w.len() / 2]
            );
            ui.command(vc_ui::ui::WindowCommand::Close);
        }
    }
    fn frame_done(&mut self, i: &FrameInfo) {
        self.0.push(*i)
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let o = Options {
        quiet: true,
        size: (300.0, 200.0),
        min_size: (100.0, 100.0),
        display: std::env::args().nth(1),
        ..Default::default()
    };
    app::run(o, |_| (), |_, _, _| Plain(Vec::new(), std::time::Instant::now()))
}
