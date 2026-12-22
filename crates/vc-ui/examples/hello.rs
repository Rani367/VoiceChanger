//! The small program from docs/ui.md.
use vc_ui::{app, prelude::*};

#[derive(Default)]
struct Hello {
    on: bool,
    pitch: f32,
}

impl App for Hello {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        ui.with(El::col().pad(24.0).gap(14.0).w(360.0), |ui| {
            ui.label("Voice", type_::TITLE);
            Slider::new("Pitch", -12.0..=12.0).home(0.0).show(ui, &mut self.pitch);
            if Button::new(if self.on { "Stop" } else { "Start" }).key("go").primary().show(ui).clicked() {
                self.on = !self.on;
                ui.toast(Tone::Good, "Done");
            }
        });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    app::run(Options::default(), |_gpu| (), |_, _renderer, _waker| Hello::default())
}
