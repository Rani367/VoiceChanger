//! Checks the macOS title bar from inside the process: where the traffic lights are, and that
//! clicks at the top of the window reach the interface instead of the system's title bar.
#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSWindowButton};
    use objc2_foundation::NSPoint;
    use vc_ui::{app, app::FrameInfo, prelude::*, ui::WindowCommand};

    #[derive(Default)]
    struct Check {
        frames: u32,
        clicked: [bool; 2],
    }
    impl App for Check {
        fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
            ui.title_bar(|ui| {
                ui.add(El::row().w(500.0));
                self.clicked[0] |= Button::new("In the title bar").show(ui).clicked();
            });
            ui.with(El::row().at(592.0, 150.0), |ui| {
                self.clicked[1] |= Button::new("Below it").show(ui).clicked();
            });
            match self.frames {
                0..60 => ui.animate(),
                _ => {
                    println!("clicks arrived in the title bar and below it: {:?}", self.clicked);
                    ui.command(WindowCommand::Close)
                }
            }
        }
        fn frame_done(&mut self, _: &FrameInfo) {
            self.frames += 1;
            let app = NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"));
            let Some(w) = app.windows().iter().find(|w| w.isVisible() && w.frame().size.width > 300.0) else { return };
            let h = w.contentView().map_or(0.0, |v| v.frame().size.height);
            if self.frames == 10 {
                for (name, b) in [("close", NSWindowButton::CloseButton), ("zoom", NSWindowButton::ZoomButton)] {
                    if let Some(b) = w.standardWindowButton(b) {
                        let r = b.convertRect_toView(b.bounds(), None);
                        println!(
                            "{name}: x {:.0}, {:.0} below the top, {:.0} wide",
                            r.origin.x,
                            h - r.origin.y - r.size.height,
                            r.size.width
                        );
                    }
                }
                for x in [300.0, 640.0] {
                    let root = w.contentView().and_then(|v| unsafe { v.superview() });
                    let hit = root.and_then(|r| r.hitTest(NSPoint::new(x, h - 26.0)));
                    println!("a click at {x}, 26 goes to {:?}", hit.map(|v| v.class().name().to_owned()));
                }
            }
            // Through the window's own dispatch, as a real click would come. Nothing is posted
            // to the system.
            let kind = match self.frames {
                15 | 35 => NSEventType::MouseMoved,
                18 | 38 => NSEventType::LeftMouseDown,
                21 | 41 => NSEventType::LeftMouseUp,
                _ => return,
            };
            let at = NSPoint::new(620.0, h - if self.frames < 30 { 26.0 } else { 169.0 });
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, at, NSEventModifierFlags::empty(), 0.0, w.windowNumber(), None, 0, 1, 1.0,
            );
            if let Some(e) = e {
                w.sendEvent(&e)
            }
        }
    }
    // A window behind others is not drawn at all, so say where there is room.
    let options = Options { quiet: true, size: (900.0, 400.0), display: std::env::args().nth(1), ..Default::default() };
    app::run(options, |_| (), |_, _, _| Check::default())
}

#[cfg(not(target_os = "macos"))]
fn main() {}
